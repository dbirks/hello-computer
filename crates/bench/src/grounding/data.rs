use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result, bail};
use serde::Deserialize;

#[derive(Clone, Debug, Deserialize)]
pub(crate) struct Target {
    pub image: String,
    pub app: String,
    pub label: String,
    #[serde(rename = "box")]
    pub bbox: [f64; 4],
}

#[derive(Debug)]
pub(crate) struct Dataset {
    pub targets: Vec<Target>,
    /// One representative index per (image, label) pair, in file order.
    ///
    /// A label can appear in several boxes of one image (a sidebar entry and a
    /// large tile share a name). Sampling treats the pair as a single unit and
    /// scoring counts a point as a hit when it lands in any of the pair's boxes,
    /// so the representative only identifies the pair in records and annotations.
    units: BTreeMap<String, Vec<usize>>,
}

impl Dataset {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("targets.jsonl");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let mut targets = Vec::new();
        let mut units: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut seen: BTreeSet<(String, String)> = BTreeSet::new();
        for (line_number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let target: Target = serde_json::from_str(line)
                .with_context(|| format!("invalid target on line {}", line_number + 1))?;
            validate(&target)
                .with_context(|| format!("invalid target on line {}", line_number + 1))?;
            let index = targets.len();
            if seen.insert((target.image.clone(), target.label.clone())) {
                units.entry(target.image.clone()).or_default().push(index);
            }
            targets.push(target);
        }
        if targets.is_empty() {
            bail!("{} contains no targets", path.display());
        }
        Ok(Self { targets, units })
    }

    /// Selects one target per (image, label) pair, in seeded round-robin
    /// order across images.
    pub fn sample(&self, count: usize, seed: u64) -> Vec<usize> {
        let unit_count = self.units.values().map(Vec::len).sum();
        let count = count.min(unit_count);
        let mut random = SplitMix64::new(seed);
        let mut names: Vec<String> = self.units.keys().cloned().collect();
        shuffle(&mut names, &mut random);
        let mut queues: BTreeMap<String, Vec<usize>> = self
            .units
            .iter()
            .map(|(name, indices)| (name.clone(), indices.clone()))
            .collect();
        for indices in queues.values_mut() {
            shuffle(indices, &mut random);
        }
        let mut selected = Vec::with_capacity(count);
        while selected.len() < count {
            let mut progressed = false;
            for name in &names {
                let next = queues.get_mut(name).and_then(Vec::pop);
                if let Some(index) = next {
                    selected.push(index);
                    progressed = true;
                    if selected.len() == count {
                        break;
                    }
                }
            }
            if !progressed {
                break;
            }
        }
        selected.sort_unstable();
        selected
    }

    /// Every box in `image` that carries `label`, in file order.
    pub fn boxes_for(&self, image: &str, label: &str) -> Vec<[f64; 4]> {
        self.targets
            .iter()
            .filter(|target| target.image == image && target.label == label)
            .map(|target| target.bbox)
            .collect()
    }
}

fn validate(target: &Target) -> Result<()> {
    if target.image.is_empty() || target.app.is_empty() || target.label.is_empty() {
        bail!("image, app and label must not be empty");
    }
    if target.bbox.iter().any(|value| !value.is_finite()) {
        bail!("box contains a non-finite coordinate");
    }
    let [x1, y1, x2, y2] = target.bbox;
    if !(0.0..=1.0).contains(&x1)
        || !(0.0..=1.0).contains(&y1)
        || !(0.0..=1.0).contains(&x2)
        || !(0.0..=1.0).contains(&y2)
        || x1 > x2
        || y1 > y2
    {
        bail!("box is not an ordered pair of normalized corners");
    }
    Ok(())
}

fn shuffle<T>(values: &mut [T], random: &mut SplitMix64) {
    for index in (1..values.len()).rev() {
        let other = random.index(index + 1);
        values.swap(index, other);
    }
}

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e3779b97f4a7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d049bb133111eb);
        value ^ (value >> 31)
    }

    fn index(&mut self, length: usize) -> usize {
        (self.next() % length as u64) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sampling_is_seeded_and_covers_images() {
        let mut lines = Vec::new();
        let mut expected_units: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        let mut index = 0;
        for image in ["a.png", "b.png", "c.png"] {
            for suffix in 0..3 {
                lines.push(format!(
                    "{{\"image\":\"{image}\",\"app\":\"mail\",\"label\":\"label {suffix}\",\"box\":[0.1,0.1,0.2,0.2]}}"
                ));
                expected_units
                    .entry(image.to_owned())
                    .or_default()
                    .push(index);
                index += 1;
            }
        }
        let directory = tempfile::tempdir().expect("temp directory");
        std::fs::write(directory.path().join("targets.jsonl"), lines.join("\n"))
            .expect("write targets");
        let dataset = Dataset::load(directory.path()).expect("load dataset");
        let first = dataset.sample(6, 42);
        assert_eq!(first, dataset.sample(6, 42));
        for image in ["a.png", "b.png", "c.png"] {
            assert_eq!(
                first
                    .iter()
                    .filter(|index| dataset.targets[**index].image == image)
                    .count(),
                2
            );
        }
        assert_eq!(dataset.units, expected_units);
    }

    #[test]
    fn duplicate_labels_are_one_sampling_unit_and_keep_all_boxes() {
        let directory = tempfile::tempdir().expect("temp directory");
        std::fs::write(
            directory.path().join("targets.jsonl"),
            concat!(
                "{\"image\":\"m.png\",\"app\":\"music\",\"label\":\"Open playlist X\",\"box\":[0.0,0.0,0.1,0.1]}\n",
                "{\"image\":\"m.png\",\"app\":\"music\",\"label\":\"Open playlist X\",\"box\":[0.5,0.5,0.6,0.6]}\n",
                "{\"image\":\"m.png\",\"app\":\"music\",\"label\":\"Other\",\"box\":[0.2,0.2,0.3,0.3]}\n"
            ),
        )
        .expect("write targets");
        let dataset = Dataset::load(directory.path()).expect("load dataset");
        // Asking for more than exists still returns each (image, label) pair once.
        let selected = dataset.sample(1000, 7);
        assert_eq!(selected, vec![0, 2]);
        assert_eq!(
            dataset.boxes_for("m.png", "Open playlist X"),
            vec![[0.0, 0.0, 0.1, 0.1], [0.5, 0.5, 0.6, 0.6]]
        );
        assert!(dataset.boxes_for("m.png", "Missing").is_empty());
    }
}
