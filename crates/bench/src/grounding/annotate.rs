use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use agent_types::{NormBox, NormPoint};
use anyhow::{Context, Result, anyhow};

use super::data::Dataset;
use super::image::{self, ImageSource};
use super::report::ResultRecord;

pub fn draw_worst_misses(
    data_root: &Path,
    dataset: &Dataset,
    sources: &BTreeMap<String, Arc<ImageSource>>,
    records: &[ResultRecord],
    model: &str,
) -> Result<()> {
    let mut worst: Vec<&ResultRecord> = records
        .iter()
        .filter(|record| record.hit == Some(false) && record.point.is_some())
        .collect();
    worst.sort_by(|a, b| {
        b.distance_px
            .unwrap_or(0.0)
            .total_cmp(&a.distance_px.unwrap_or(0.0))
    });
    let directory = data_root.join("misses").join(safe_name(model, "model"));
    std::fs::create_dir_all(&directory)
        .with_context(|| format!("could not create {}", directory.display()))?;
    // Remove annotations from earlier runs so the directory only ever holds
    // the worst misses of this run.
    let previous = std::fs::read_dir(&directory)
        .with_context(|| format!("could not read {}", directory.display()))?;
    for entry in previous.flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) == Some("png") {
            let _ = std::fs::remove_file(&path);
        }
    }
    for (rank, record) in worst.iter().take(20).enumerate() {
        let target = dataset
            .targets
            .get(record.target_index)
            .ok_or_else(|| anyhow!("invalid target index in result"))?;
        let source = sources
            .get(&target.image)
            .ok_or_else(|| anyhow!("missing image for miss annotation"))?;
        let bbox = NormBox::new(
            target.bbox[0],
            target.bbox[1],
            target.bbox[2],
            target.bbox[3],
        );
        let point_values = record.point.ok_or_else(|| anyhow!("miss has no point"))?;
        let point = NormPoint::new(point_values[0], point_values[1]);
        let stem = Path::new(&target.image)
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or("image");
        let output = directory.join(format!("{:03}_{}.png", rank + 1, safe_name(stem, "image")));
        image::annotate(source, bbox, point, &target.label, &output)
            .map_err(|error| anyhow!("could not annotate {}: {error}", output.display()))?;
    }
    Ok(())
}

fn safe_name(value: &str, fallback: &str) -> String {
    let name: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        fallback.into()
    } else {
        name
    }
}
