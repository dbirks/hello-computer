//! The encoded pictures a client remembers, so a growing conversation does
//! not pay for encoding the same picture again with every call.

#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use image::RgbImage;

/// One remembered picture: a weak handle onto the original and its data URL.
/// The entry lives as long as the picture; `Arc::ptr_eq` after an upgrade
/// recognises it, never the address alone, which a freed picture leaves free.
struct Entry {
    image: Weak<RgbImage>,
    url: Arc<str>,
}

/// A small list of encoded pictures, shared by every clone of one client.
/// The lock is never held while encoding or across an await point, so two
/// calls that encode the same picture at once are allowed and give the same
/// result. Dead entries are thrown out whenever the list is used.
#[derive(Default)]
pub(super) struct ImageMemory {
    entries: Mutex<Vec<Entry>>,
    /// How many pictures were actually encoded. Only exists in tests.
    #[cfg(test)]
    encodes: AtomicUsize,
}

impl ImageMemory {
    /// The data URL remembered for this picture, or `None` when it is new
    /// or gone.
    pub(super) fn get(&self, image: &Arc<RgbImage>) -> Option<Arc<str>> {
        let entries = lock(&self.entries);
        for entry in entries.iter() {
            if let Some(alive) = entry.image.upgrade()
                && Arc::ptr_eq(&alive, image)
            {
                return Some(Arc::clone(&entry.url));
            }
        }
        None
    }

    /// Remember the data URL of this picture, replacing any entry for it.
    pub(super) fn put(&self, image: &Arc<RgbImage>, url: Arc<str>) {
        let mut entries = lock(&self.entries);
        for entry in entries.iter_mut() {
            if let Some(alive) = entry.image.upgrade()
                && Arc::ptr_eq(&alive, image)
            {
                entry.url = url;
                return;
            }
        }
        entries.push(Entry {
            image: Arc::downgrade(image),
            url,
        });
    }
}

/// Lock the list and throw its dead entries out. A panic that poisoned the
/// lock is recovered from: it must not end a run.
fn lock(entries: &Mutex<Vec<Entry>>) -> MutexGuard<'_, Vec<Entry>> {
    let mut entries = match entries.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    };
    entries.retain(|entry| entry.image.strong_count() > 0);
    entries
}

#[cfg(test)]
impl ImageMemory {
    /// Count one picture that is about to be encoded.
    pub(super) fn note_encode(&self) {
        self.encodes.fetch_add(1, Ordering::Relaxed);
    }

    /// How many pictures were actually encoded so far.
    pub(super) fn encode_count(&self) -> usize {
        self.encodes.load(Ordering::Relaxed)
    }

    /// How many live pictures the list remembers right now.
    pub(super) fn live_count(&self) -> usize {
        lock(&self.entries).len()
    }
}

#[cfg(test)]
mod tests {
    use image::Rgb;

    use super::*;

    fn picture() -> Arc<RgbImage> {
        Arc::new(RgbImage::from_pixel(2, 2, Rgb([1, 2, 3])))
    }

    #[test]
    fn a_picture_is_found_until_another_arc_takes_its_place() {
        // The entry is found by the picture itself; a new allocation with
        // the same pixels is a miss, because matching on the address alone
        // would send the wrong picture.
        let memory = ImageMemory::default();
        let image = picture();
        memory.put(&image, Arc::from("url"));
        assert_eq!(memory.get(&image).as_deref(), Some("url"));
        assert!(memory.get(&picture()).is_none());
    }

    #[test]
    fn an_entry_disappears_with_its_picture() {
        let memory = ImageMemory::default();
        let first = picture();
        memory.put(&first, Arc::from("url"));
        assert_eq!(memory.live_count(), 1);
        drop(first);
        // Any later use of the list throws the dead entry out.
        assert!(memory.get(&picture()).is_none());
        assert_eq!(memory.live_count(), 0);
    }

    #[test]
    fn putting_the_same_picture_twice_keeps_one_entry() {
        let memory = ImageMemory::default();
        let image = picture();
        memory.put(&image, Arc::from("first"));
        memory.put(&image, Arc::from("second"));
        assert_eq!(memory.live_count(), 1);
        assert_eq!(memory.get(&image).as_deref(), Some("second"));
    }

    #[test]
    fn a_poisoned_lock_does_not_end_a_run() {
        let memory = ImageMemory::default();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = memory.entries.lock().unwrap();
            panic!("poison the lock on purpose");
        }));
        assert!(panicked.is_err());
        let image = picture();
        memory.put(&image, Arc::from("url"));
        assert_eq!(memory.get(&image).as_deref(), Some("url"));
    }
}
