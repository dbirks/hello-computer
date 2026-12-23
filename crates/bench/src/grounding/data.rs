use std::collections::BTreeMap;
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
    images: BTreeMap<String, Vec<usize>>,
}

impl Dataset {
    pub fn load(root: &Path) -> Result<Self> {
        let path = root.join("targets.jsonl");
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("could not read {}", path.display()))?;
        let mut targets = Vec::new();
        let mut images: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (line_number, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let target: Target = serde_json::from_str(line)
                .with_context(|| format!("invalid target on line {}", line_number + 1))?;
            validate(&target)
                .with_context(|| format!("invalid target on line {}", line_number + 1))?;
            let index = targets.len();
            images.entry(target.image.clone()).or_default().push(index);
            targets.push(target);
        }
        if targets.is_empty() {
            bail!("{} contains no targets", path.display());
        }
        Ok(Self { targets, images })
    }

    /// Selects targets in seeded round-robin order across images.
    pub fn sample(&self, count: usize, seed: u64) -> Vec<usize> {
        let count = count.min(self.targets.len());
        let mut random = SplitMix64::new(seed);
        let mut names: Vec<String> = self.images.keys().cloned().collect();
        shuffle(&mut names, &mut random);
        let mut queues: BTreeMap<String, Vec<usize>> = self
            .images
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
        let mut targets = Vec::new();
        for image in ["a.png", "b.png", "c.png"] {
            for _ in 0..3 {
                targets.push(Target {
                    image: image.into(),
                    app: "mail".into(),
                    label: "label".into(),
                    bbox: [0.1, 0.1, 0.2, 0.2],
                });
            }
        }
        let dataset = Dataset {
            images: BTreeMap::from([
                ("a.png".into(), vec![0, 1, 2]),
                ("b.png".into(), vec![3, 4, 5]),
                ("c.png".into(), vec![6, 7, 8]),
            ]),
            targets,
        };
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
    }
}
