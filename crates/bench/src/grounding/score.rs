use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agent_types::{NormBox, NormPoint, Usage};
use anyhow::{Result, anyhow};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use super::annotate::draw_worst_misses;
use super::data::{Dataset, Target};
use super::image::ImageSource;
use super::model::{BatchOutput, Grounder};
use super::report::{Report, ResultRecord};

#[derive(Debug)]
struct Batch {
    source: Arc<ImageSource>,
    targets: Vec<(usize, Target)>,
}

#[derive(Debug)]
pub(crate) struct ExecuteOptions<'a> {
    pub data_root: &'a Path,
    pub dataset: &'a Dataset,
    pub selected: Vec<usize>,
    pub batch_size: usize,
    pub concurrency: usize,
    pub grounder: Grounder,
    pub model: &'a str,
    pub seed: u64,
    pub requested: usize,
}

pub(crate) async fn execute(options: ExecuteOptions<'_>) -> Result<Report> {
    let ExecuteOptions {
        data_root,
        dataset,
        selected,
        batch_size,
        concurrency,
        grounder,
        model,
        seed,
        requested,
    } = options;
    let backend = match &grounder {
        Grounder::Chat(_) => "chat",
        Grounder::Valen(_) => "valen",
    };
    let mut sources: BTreeMap<String, Arc<ImageSource>> = BTreeMap::new();
    let mut grouped: BTreeMap<String, Vec<(usize, Target)>> = BTreeMap::new();
    for &index in &selected {
        let target = dataset
            .targets
            .get(index)
            .ok_or_else(|| anyhow!("invalid sampled target index"))?
            .clone();
        if !sources.contains_key(&target.image) {
            let path = data_root.join(&target.image);
            let source = ImageSource::load(&path)
                .map_err(|error| anyhow!("could not load {}: {error}", path.display()))?;
            sources.insert(target.image.clone(), Arc::new(source));
        }
        grouped
            .entry(target.image.clone())
            .or_default()
            .push((index, target));
    }
    let mut batches = Vec::new();
    for (image, targets) in grouped {
        let source = sources
            .get(&image)
            .ok_or_else(|| anyhow!("missing image source for {image}"))?
            .clone();
        for chunk in targets.chunks(batch_size) {
            batches.push(Batch {
                source: source.clone(),
                targets: chunk.to_vec(),
            });
        }
    }

    let grounder = Arc::new(grounder);
    let semaphore = Arc::new(Semaphore::new(concurrency));
    let mut tasks = JoinSet::new();
    for batch in batches {
        let grounder = grounder.clone();
        let semaphore = semaphore.clone();
        tasks.spawn(async move {
            let targets: Vec<Target> = batch
                .targets
                .iter()
                .map(|(_, target)| target.clone())
                .collect();
            let result = match semaphore.acquire().await {
                Ok(_permit) => grounder.locate(&batch.source, &targets).await,
                Err(error) => Err(error.to_string()),
            };
            (batch, result)
        });
    }
    let mut records: BTreeMap<usize, ResultRecord> = BTreeMap::new();
    let mut usage = Usage::default();
    while let Some(joined) = tasks.join_next().await {
        let (batch, result) = joined.map_err(|error| anyhow!("grounding task failed: {error}"))?;
        match result {
            Ok(output) => {
                accumulate_usage(&mut usage, &output);
                if output.points.len() != batch.targets.len()
                    || output.confidence.len() != batch.targets.len()
                {
                    for (target_index, target) in batch.targets {
                        let record = error_record(
                            target_index,
                            &target,
                            &batch.source,
                            "model returned the wrong number of answers",
                        );
                        records.insert(target_index, record);
                    }
                    continue;
                }
                let answers = output.points.into_iter().zip(output.confidence);
                for ((target_index, target), (point, confidence)) in
                    batch.targets.into_iter().zip(answers)
                {
                    let record = score_record(
                        target_index,
                        &target,
                        &batch.source,
                        point,
                        Some(confidence),
                        output.latency,
                    );
                    records.insert(target_index, record);
                }
            }
            Err(error) => {
                for (target_index, target) in batch.targets {
                    let record = error_record(target_index, &target, &batch.source, &error);
                    records.insert(target_index, record);
                }
            }
        }
    }
    let records = selected
        .iter()
        .map(|index| {
            records
                .remove(index)
                .ok_or_else(|| anyhow!("target {index} was not scored"))
        })
        .collect::<Result<Vec<_>>>()?;
    draw_worst_misses(data_root, dataset, &sources, &records, model)?;
    Ok(Report::new(model, backend, seed, requested, records, usage))
}

fn accumulate_usage(total: &mut Usage, output: &BatchOutput) {
    total.prompt_tokens = total
        .prompt_tokens
        .saturating_add(output.usage.prompt_tokens);
    total.completion_tokens = total
        .completion_tokens
        .saturating_add(output.usage.completion_tokens);
    total.cached_tokens = total
        .cached_tokens
        .saturating_add(output.usage.cached_tokens);
}

fn score_record(
    target_index: usize,
    target: &Target,
    source: &ImageSource,
    point: NormPoint,
    confidence: Option<f64>,
    latency: Duration,
) -> ResultRecord {
    let bbox = NormBox::new(
        target.bbox[0],
        target.bbox[1],
        target.bbox[2],
        target.bbox[3],
    );
    let hit = bbox.contains(point);
    let distance = (!hit).then(|| miss_distance(bbox, point, source.size()));
    ResultRecord {
        target_index,
        image: target.image.clone(),
        app: target.app.clone(),
        label: target.label.clone(),
        size: size_bucket(target, source),
        hit: Some(hit),
        error: None,
        distance_px: distance,
        point: Some([point.x, point.y]),
        confidence,
        latency_ms: u64::try_from(latency.as_millis()).unwrap_or(u64::MAX),
    }
}

fn error_record(
    target_index: usize,
    target: &Target,
    source: &ImageSource,
    error: &str,
) -> ResultRecord {
    ResultRecord {
        target_index,
        image: target.image.clone(),
        app: target.app.clone(),
        label: target.label.clone(),
        size: size_bucket(target, source),
        hit: None,
        error: Some(error.to_owned()),
        distance_px: None,
        point: None,
        confidence: None,
        latency_ms: 0,
    }
}

fn size_bucket(target: &Target, source: &ImageSource) -> String {
    let size = source.size();
    let width = (target.bbox[2] - target.bbox[0]) * f64::from(size.width);
    let height = (target.bbox[3] - target.bbox[1]) * f64::from(size.height);
    let short_side = width.min(height);
    if short_side < 32.0 {
        "small".into()
    } else if short_side < 96.0 {
        "medium".into()
    } else {
        "large".into()
    }
}

fn miss_distance(bbox: NormBox, point: NormPoint, size: agent_types::ScreenSize) -> f64 {
    let (px, py) = point.to_pixels(size);
    let first = NormPoint::new(bbox.x1, bbox.y1).to_pixels(size);
    let second = NormPoint::new(bbox.x2, bbox.y2).to_pixels(size);
    let dx = (f64::from(first.0) - f64::from(px))
        .max(0.0)
        .max(f64::from(px) - f64::from(second.0));
    let dy = (f64::from(first.1) - f64::from(py))
        .max(0.0)
        .max(f64::from(py) - f64::from(second.1));
    dx.hypot(dy)
}
