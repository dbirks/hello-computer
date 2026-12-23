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

/// A point this close to the origin counts as the model giving up.
///
/// Some servers answer unanswerable Locate questions with (0, 0). Recording
/// that as a miss with a distance would inflate the miss count and skew the
/// miss-distance statistics, so it is reported as "no answer" instead.
const NO_ANSWER_EPSILON: f64 = 1e-6;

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
                        dataset,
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
    dataset: &Dataset,
    source: &ImageSource,
    point: NormPoint,
    confidence: Option<f64>,
    latency: Duration,
) -> ResultRecord {
    let latency_ms = u64::try_from(latency.as_millis()).unwrap_or(u64::MAX);
    let gave_up = point.x.abs() <= NO_ANSWER_EPSILON && point.y.abs() <= NO_ANSWER_EPSILON;
    if gave_up {
        return ResultRecord {
            target_index,
            image: target.image.clone(),
            app: target.app.clone(),
            label: target.label.clone(),
            size: size_bucket(target, source),
            hit: None,
            error: None,
            distance_px: None,
            point: Some([point.x, point.y]),
            confidence,
            no_answer: true,
            latency_ms,
        };
    }
    // The label may appear in several boxes of this image (sidebar entry plus
    // large tile); a point in any of them is a hit, and a miss is measured to
    // the nearest of them.
    let boxes: Vec<NormBox> = dataset
        .boxes_for(&target.image, &target.label)
        .into_iter()
        .map(|bbox| NormBox::new(bbox[0], bbox[1], bbox[2], bbox[3]))
        .collect();
    let hit = boxes.iter().any(|bbox| bbox.contains(point));
    let distance = (!hit).then(|| {
        boxes
            .iter()
            .map(|bbox| miss_distance(*bbox, point, source.size()))
            .fold(f64::INFINITY, f64::min)
    });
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
        no_answer: false,
        latency_ms,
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
        no_answer: false,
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A 24-byte file with a PNG signature and the dimensions we need.
    /// ImageSource only parses the header for scoring.
    fn fake_source(directory: &std::path::Path, width: u32, height: u32) -> ImageSource {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);
        bytes.extend_from_slice(&[0; 8]);
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        let path = directory.join("screen.png");
        std::fs::write(&path, bytes).expect("write fake png");
        ImageSource::load(&path).expect("load fake png")
    }

    fn two_box_dataset(directory: &std::path::Path) -> Dataset {
        let lines = concat!(
            "{\"image\":\"screen.png\",\"app\":\"music\",\"label\":\"Open playlist X\",\"box\":[0.0,0.0,0.1,0.1]}\n",
            "{\"image\":\"screen.png\",\"app\":\"music\",\"label\":\"Open playlist X\",\"box\":[0.5,0.5,0.6,0.6]}\n"
        );
        std::fs::write(directory.join("targets.jsonl"), lines).expect("write targets");
        Dataset::load(directory).expect("load dataset")
    }

    #[test]
    fn a_point_in_any_box_with_the_label_is_a_hit() {
        let directory = tempfile::tempdir().expect("temp directory");
        let dataset = two_box_dataset(directory.path());
        let source = fake_source(directory.path(), 1280, 800);
        // Inside the large tile, not the sidebar entry, but the same label.
        let record = score_record(
            0,
            &dataset.targets[0],
            &dataset,
            &source,
            NormPoint::new(0.55, 0.55),
            Some(0.9),
            Duration::from_millis(12),
        );
        assert_eq!(record.hit, Some(true));
        assert_eq!(record.distance_px, None);
        assert!(!record.no_answer);
    }

    #[test]
    fn a_miss_is_measured_to_the_nearest_box_with_the_label() {
        let directory = tempfile::tempdir().expect("temp directory");
        let dataset = two_box_dataset(directory.path());
        let source = fake_source(directory.path(), 1280, 800);
        let record = score_record(
            0,
            &dataset.targets[0],
            &dataset,
            &source,
            NormPoint::new(0.55, 0.7),
            None,
            Duration::from_millis(12),
        );
        assert_eq!(record.hit, Some(false));
        // 0.1 fraction below the tile: 0.1 * 800 px.
        let expected = 0.1 * 800.0;
        let distance = record.distance_px.expect("miss has a distance");
        assert!((distance - expected).abs() < 0.01);
    }

    #[test]
    fn an_origin_answer_is_reported_as_no_answer() {
        let directory = tempfile::tempdir().expect("temp directory");
        let dataset = two_box_dataset(directory.path());
        let source = fake_source(directory.path(), 1280, 800);
        let record = score_record(
            0,
            &dataset.targets[0],
            &dataset,
            &source,
            NormPoint::new(0.0, 0.0),
            Some(0.1),
            Duration::from_millis(12),
        );
        assert!(record.no_answer);
        assert_eq!(record.hit, None);
        assert_eq!(record.distance_px, None);
        assert_eq!(record.error, None);
        assert_eq!(record.latency_ms, 12);
    }
}
