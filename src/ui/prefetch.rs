//! One speculative NetEase request, which foreground playback can take over.
use crate::music::{AudioError, AudioProgress};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub(super) struct Fetch<T> {
    pub id: u64,
    pub cancel: Arc<AtomicBool>,
    pub progress: Arc<AudioProgress>,
    reply: mpsc::SyncSender<Result<T, AudioError>>,
}

impl<T> Fetch<T> {
    pub fn finish(self, result: Result<T, AudioError>) {
        let _ = self.reply.send(result);
    }
}

pub(super) struct Attempt<T> {
    cancel: Arc<AtomicBool>,
    progress: Arc<AudioProgress>,
    reply: mpsc::Receiver<Result<T, AudioError>>,
    completed: bool,
}

impl<T> Attempt<T> {
    pub fn pair(id: u64) -> (Self, Fetch<T>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(AudioProgress::new());
        let (send, reply) = mpsc::sync_channel(1);
        (
            Self {
                cancel: cancel.clone(),
                progress: progress.clone(),
                reply,
                completed: false,
            },
            Fetch {
                id,
                cancel,
                progress,
                reply: send,
            },
        )
    }

    pub fn take_ready(&mut self) -> Option<Result<T, AudioError>> {
        let result = self.reply.try_recv().ok()?;
        self.completed = true;
        Some(result)
    }

    pub fn wait(mut self, cancelled: &AtomicBool, idle_timeout: Duration) -> Result<T, AudioError> {
        // Taking over a prefetch gives it a foreground grace period.
        self.progress.mark();
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Err("已取消播放。".into());
            }
            let remaining = idle_timeout.saturating_sub(self.progress.idle_for());
            match self
                .reply
                .recv_timeout(remaining.min(Duration::from_millis(50)))
            {
                Ok(result) => {
                    self.completed = true;
                    return result;
                }
                Err(mpsc::RecvTimeoutError::Timeout)
                    if !remaining.is_zero() || self.progress.idle_for() < idle_timeout => {}
                Err(mpsc::RecvTimeoutError::Timeout) => return Err(AudioError::TimedOut),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("网易云取音请求已中断。".into());
                }
            }
        }
    }
}

impl<T> Drop for Attempt<T> {
    fn drop(&mut self) {
        if !self.completed {
            self.cancel.store(true, Ordering::Release);
        }
    }
}

struct Reservation<K, T> {
    key: K,
    next_index: usize,
    attempt: Option<Attempt<T>>,
}

pub(super) struct Prefetch<K, T> {
    reserved: Option<Reservation<K, T>>,
    busy: Option<u64>,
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
    pub fn next_index(&self, key: &K) -> Option<usize> {
        self.reserved
            .as_ref()
            .filter(|slot| &slot.key == key)
            .map(|slot| slot.next_index)
    }

    /// Keep shuffle's automatic choice stable until the queue context changes.
    pub fn reserve(&mut self, key: K, next_index: usize) {
        if self.next_index(&key).is_none() {
            self.reserved = Some(Reservation {
                key,
                next_index,
                attempt: None,
            });
        }
    }

    pub fn begin(&mut self, key: &K) -> Option<Fetch<T>> {
        let slot = self.reserved.as_mut()?;
        if self.busy.is_some() || &slot.key != key || slot.attempt.is_some() {
            return None;
        }
        self.last_id = self.last_id.wrapping_add(1);
        let (attempt, fetch) = Attempt::pair(self.last_id);
        slot.attempt = Some(attempt);
        self.busy = Some(fetch.id);
        Some(fetch)
    }

    pub fn complete(&mut self, id: u64) {
        if self.busy == Some(id) {
            self.busy = None;
        }
    }

    pub fn take(&mut self, key: &K) -> Option<(usize, Option<Attempt<T>>)> {
        self.reserved
            .take()
            .filter(|slot| &slot.key == key)
            .map(|slot| (slot.next_index, slot.attempt))
    }

    pub fn take_for(&mut self, key: &K, index: usize) -> Option<Attempt<T>> {
        if self.next_index(key) != Some(index) {
            return None;
        }
        self.take(key)?.1
    }

    pub fn clear(&mut self) {
        self.reserved = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matching_track_takes_over_an_in_flight_request_without_cancelling_it() {
        let mut prefetch = Prefetch::default();
        prefetch.reserve(42, 7);
        prefetch.reserve(42, 2);
        let fetch = prefetch.begin(&42).unwrap();
        let cancel = fetch.cancel.clone();
        let attempt = prefetch.take_for(&42, 7).unwrap();
        prefetch.clear();
        assert!(!cancel.load(Ordering::Acquire));
        fetch.finish(Ok("audio"));
        assert_eq!(
            attempt
                .wait(&AtomicBool::new(false), Duration::from_secs(1))
                .unwrap(),
            "audio"
        );
        assert!(!cancel.load(Ordering::Acquire));
    }

    #[test]
    fn different_track_cancels_speculation_and_stale_completion_cannot_release_a_new_worker() {
        let mut prefetch = Prefetch::<_, ()>::default();
        prefetch.reserve(1, 3);
        let old = prefetch.begin(&1).unwrap();
        assert!(prefetch.take_for(&1, 4).is_none());
        prefetch.reserve(2, 4);
        assert!(old.cancel.load(Ordering::Acquire));
        assert!(prefetch.begin(&2).is_none());
        prefetch.complete(old.id);
        let new = prefetch.begin(&2).unwrap();
        prefetch.complete(old.id);
        prefetch.reserve(3, 5);
        assert!(prefetch.begin(&3).is_none());
        prefetch.complete(new.id);
        assert!(prefetch.begin(&3).is_some());
    }

    #[test]
    fn no_response_cancels_the_attempt() {
        let (attempt, fetch) = Attempt::<()>::pair(1);
        let result = attempt.wait(&AtomicBool::new(false), Duration::from_millis(20));
        assert!(matches!(result, Err(AudioError::TimedOut)));
        assert!(fetch.cancel.load(Ordering::Acquire));
    }

    #[test]
    fn failed_prefetch_is_delivered_once_and_does_not_restart_each_tick() {
        let mut prefetch = Prefetch::<_, ()>::default();
        prefetch.reserve(1, 3);
        let fetch = prefetch.begin(&1).unwrap();
        let id = fetch.id;
        fetch.finish(Err(AudioError::Unavailable));
        prefetch.complete(id);
        assert!(prefetch.begin(&1).is_none());

        let attempt = prefetch.take_for(&1, 3).unwrap();
        let result = attempt.wait(&AtomicBool::new(false), Duration::from_secs(1));
        assert!(matches!(result, Err(AudioError::Unavailable)));
        assert!(prefetch.take_for(&1, 3).is_none());
    }
}
