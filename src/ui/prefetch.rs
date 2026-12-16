//! A reservation for the *automatic* next item, with at most one worker alive.
//! Transport, cache policy and the user-visible queue are owned by the caller.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub(super) struct Fetch {
    pub id: u64,
    pub cancel: Arc<AtomicBool>,
}

struct Reservation<K, T> {
    key: K,
    next_index: usize,
    fetch_id: Option<u64>,
    ready: Option<T>,
}

pub(super) struct Prefetch<K, T> {
    reserved: Option<Reservation<K, T>>,
    busy: Option<Fetch>,
    last_id: u64,
}

impl<K, T> Default for Prefetch<K, T> {
    fn default() -> Self {
        Self {
            reserved: None,
            busy: None,
            last_id: 0,
        }
    }
}

impl<K: Eq, T> Prefetch<K, T> {
    pub fn is_reserved(&self, key: &K) -> bool {
        self.next_index(key).is_some()
    }

    pub fn next_index(&self, key: &K) -> Option<usize> {
        self.reserved
            .as_ref()
            .filter(|slot| &slot.key == key)
            .map(|slot| slot.next_index)
    }

    /// Select the next index once per context, even without a download. This
    /// gives shuffle a stable choice without changing manual skip behavior.
    pub fn reserve(&mut self, key: K, next_index: usize) {
        if self.is_reserved(&key) {
            return;
        }
        self.clear();
        self.reserved = Some(Reservation {
            key,
            next_index,
            fetch_id: None,
            ready: None,
        });
    }

    pub fn begin(&mut self, key: &K) -> Option<Fetch> {
        if self.busy.is_some() {
            return None;
        }
        let slot = self.reserved.as_mut()?;
        if &slot.key != key || slot.fetch_id.is_some() {
            return None;
        }
        self.last_id = self.last_id.wrapping_add(1);
        let id = self.last_id;
        let cancel = Arc::new(AtomicBool::new(false));
        slot.fetch_id = Some(id);
        self.busy = Some(Fetch {
            id,
            cancel: cancel.clone(),
        });
        Some(Fetch { id, cancel })
    }

    /// Completion must be sent even on cancellation or failure. Cancelling
    /// never frees the worker slot until its matching completion arrives.
    pub fn complete(&mut self, id: u64, ready: Option<T>) {
        if !self.busy.as_ref().is_some_and(|fetch| fetch.id == id) {
            return;
        }
        let fetch = self.busy.take().unwrap();
        if !fetch.cancel.load(Ordering::Acquire)
            && let Some(slot) = &mut self.reserved
            && slot.fetch_id == Some(id)
        {
            slot.ready = ready;
        }
    }

    /// The automatic transition consumes the choice, never waits for I/O,
    /// and cancels pending speculation before foreground playback starts.
    pub fn take(&mut self, key: &K) -> Option<(usize, Option<T>)> {
        let slot = self.reserved.take();
        self.clear();
        slot.filter(|slot| &slot.key == key)
            .map(|slot| (slot.next_index, slot.ready))
    }

    pub fn clear(&mut self) {
        if let Some(fetch) = &self.busy {
            fetch.cancel.store(true, Ordering::Release);
        }
        self.reserved = None;
    }
}

impl<K, T> Drop for Prefetch<K, T> {
    fn drop(&mut self) {
        if let Some(fetch) = &self.busy {
            fetch.cancel.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shuffle_choice_is_stable_and_prepared_value_is_consumed_once() {
        let mut p = Prefetch::default();
        p.reserve(42, 7);
        p.reserve(42, 2);
        let f = p.begin(&42).unwrap();
        p.complete(f.id, Some("audio"));
        assert!(p.begin(&42).is_none());
        assert_eq!(p.take(&42), Some((7, Some("audio"))));
        assert!(p.take(&42).is_none());
        assert!(!f.cancel.load(Ordering::Acquire));
    }

    #[test]
    fn play_next_does_not_wait_when_the_download_is_not_ready() {
        let mut p = Prefetch::<_, ()>::default();
        p.reserve(1, 3);
        let f = p.begin(&1).unwrap();
        assert_eq!(p.take(&1), Some((3, None)));
        assert!(f.cancel.load(Ordering::Acquire));
        p.reserve(2, 4);
        assert!(p.begin(&2).is_none());
        p.complete(f.id, Some(()));
        assert!(p.begin(&2).is_some());
    }

    #[test]
    fn late_duplicate_completion_cannot_clear_or_replace_new_work() {
        let mut p = Prefetch::default();
        p.reserve(1, 3);
        let old = p.begin(&1).unwrap();
        p.reserve(2, 4);
        assert!(old.cancel.load(Ordering::Acquire));
        assert!(p.begin(&2).is_none());
        p.complete(old.id, Some(10));
        let new = p.begin(&2).unwrap();
        p.complete(old.id, Some(20));
        assert!(!new.cancel.load(Ordering::Acquire));
        p.complete(new.id, Some(30));
        assert_eq!(p.take(&2), Some((4, Some(30))));
    }

    #[test]
    fn switching_context_drops_a_completed_payload_without_reuse() {
        let mut p = Prefetch::default();
        p.reserve(("playlist-a", 1, "high"), 5);
        let f = p.begin(&("playlist-a", 1, "high")).unwrap();
        p.complete(f.id, Some(8));
        assert!(p.take(&("playlist-b", 1, "high")).is_none());
        assert!(!p.is_reserved(&("playlist-a", 1, "high")));
    }

    #[test]
    fn failed_fetch_is_not_retried_every_tick() {
        let mut p = Prefetch::<_, ()>::default();
        p.reserve("key", 4);
        let f = p.begin(&"key").unwrap();
        p.complete(f.id, None);
        assert!(p.begin(&"key").is_none());
        assert_eq!(p.take(&"key"), Some((4, None)));
    }

    #[test]
    fn source_drop_cancels_waiting_network_worker() {
        let mut p = Prefetch::<_, ()>::default();
        p.reserve(7, 4);
        assert!(p.begin(&8).is_none());
        let f = p.begin(&7).unwrap();
        drop(p);
        assert!(f.cancel.load(Ordering::Acquire));
    }
}
