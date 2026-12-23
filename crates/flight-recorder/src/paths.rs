use std::{
    fs,
    path::{Path, PathBuf},
};

use time::OffsetDateTime;

use crate::RecorderError;

const SLUG_LIMIT: usize = 40;

pub(crate) fn create_run_dir(root: &Path, goal: &str) -> Result<PathBuf, RecorderError> {
    let now = OffsetDateTime::now_utc();
    let timestamp = format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        now.year(),
        now.month() as u8,
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    );
    let base = format!("{timestamp}_{}", slugify(goal));
    let mut suffix = 1_u32;
    loop {
        let name = if suffix == 1 {
            base.clone()
        } else {
            format!("{base}-{suffix}")
        };
        let path = root.join(name);
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                suffix = suffix.checked_add(1).ok_or_else(|| {
                    std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        "run directory suffix exhausted",
                    )
                })?;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn slugify(goal: &str) -> String {
    let mut slug = String::new();
    let mut needs_dash = false;
    for character in goal.chars() {
        let character = character.to_ascii_lowercase();
        if character.is_ascii_alphanumeric() {
            if needs_dash && !slug.is_empty() {
                slug.push('-');
            }
            slug.push(character);
            needs_dash = false;
        } else {
            needs_dash = true;
        }
    }
    if slug.len() > SLUG_LIMIT {
        slug.truncate(SLUG_LIMIT);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        "run".to_owned()
    } else {
        slug
    }
}

#[cfg(test)]
mod tests {
    use super::slugify;

    #[test]
    fn slugs_are_bounded_and_safe() {
        assert_eq!(slugify(" Hello,   WORLD! "), "hello-world");
        assert_eq!(slugify("---"), "run");
        assert_eq!(slugify(&"a".repeat(100)), "a".repeat(40));
        assert!(
            slugify("a_b")
                .chars()
                .all(|c| { c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' })
        );
    }
}
