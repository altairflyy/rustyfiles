//! Order full Settings snapshots by submission, not by which saver acquires the file lock first.

use std::sync::Arc;

#[derive(Clone, Copy, Default)]
pub(super) struct ReloadTargets {
    pub directlook: bool,
    pub dock: bool,
}

impl ReloadTargets {
    fn include(&mut self, other: Self) {
        self.directlook |= other.directlook;
        self.dock |= other.dock;
    }
}

pub(super) struct WriteRequest<T> {
    pub serial: u64,
    pub snapshot: Arc<T>,
    pub reload: ReloadTargets,
}

/// One worker per burst, at most one waiting snapshot. If one supersedes another, its reloads are still needed.
pub(super) struct SaveQueue<T> {
    active: bool,
    pending: Option<WriteRequest<T>>,
    retry_reload: ReloadTargets,
}

impl<T> SaveQueue<T> {
    pub(super) const fn new() -> Self {
        Self { active: false, pending: None, retry_reload: ReloadTargets { directlook: false, dock: false } }
    }

    /// True if the caller must start the worker. Use the same mutex for `submit` and `take`.
    pub(super) fn submit(&mut self, mut job: WriteRequest<T>) -> bool {
        if let Some(mut pending) = self.pending.take() {
            if pending.serial > job.serial {
                std::mem::swap(&mut job, &mut pending);
            }
            job.reload.include(pending.reload);
        }
        self.pending = Some(job);
        !std::mem::replace(&mut self.active, true)
    }

    pub(super) fn take(&mut self) -> Option<WriteRequest<T>> {
        let Some(mut job) = self.pending.take() else {
            self.active = false;
            return None;
        };
        job.reload.include(std::mem::take(&mut self.retry_reload));
        Some(job)
    }

    pub(super) fn retry_reload(&mut self, reload: ReloadTargets) {
        self.retry_reload.include(reload);
    }
}

/// This lock covers persistence only; IPC runs after it is released. Synchronous saves use the same order as the worker.
pub(super) struct WriteOrder<T> {
    tried: u64,
    saved: Option<Arc<T>>,
}

impl<T> WriteOrder<T> {
    pub(super) const fn new() -> Self {
        Self { tried: 0, saved: None }
    }

    pub(super) fn save(&mut self, serial: u64, snapshot: Arc<T>, write: impl FnOnce(&T) -> bool) -> Option<Arc<T>> {
        if serial > self.tried {
            // Even a failed newer save must not let an older snapshot write its stale values; the next current save can retry.
            self.tried = serial;
            self.saved = write(&snapshot).then_some(snapshot);
        }
        self.saved.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(serial: u64, directlook: bool, dock: bool) -> WriteRequest<u64> {
        WriteRequest { serial, snapshot: Arc::new(serial), reload: ReloadTargets { directlook, dock } }
    }

    #[test]
    fn queue_coalesces_to_latest_and_preserves_both_reload_requests() {
        let mut q = SaveQueue::new();
        assert!(q.submit(job(1, true, false)));
        assert!(!q.submit(job(2, false, true)));
        let pending = q.take().unwrap();
        assert_eq!((*pending.snapshot, pending.reload.directlook, pending.reload.dock), (2, true, true));
        assert!(q.take().is_none());
        assert!(q.submit(job(3, false, false)));
    }

    #[test]
    fn failed_write_leaves_its_reload_for_the_next_snapshot() {
        let mut q = SaveQueue::new();
        assert!(q.submit(job(1, true, false)));
        let earlier = q.take().unwrap();
        q.retry_reload(earlier.reload);
        assert!(q.take().is_none());
        assert!(q.submit(job(2, false, true)));
        let pending = q.take().unwrap();
        assert_eq!((*pending.snapshot, pending.reload.directlook, pending.reload.dock), (2, true, true));
    }

    #[test]
    fn late_worker_does_not_overwrite_newer_sync_save_and_uses_its_snapshot() {
        let mut o = WriteOrder::new();
        assert_eq!(*o.save(2, Arc::new(22), |_| true).unwrap(), 22);
        assert_eq!(*o.save(1, Arc::new(11), |_| panic!("stale write")).unwrap(), 22);
    }

    #[test]
    fn failed_newer_sync_save_does_not_revive_old_intent_or_notify_as_saved() {
        let mut o = WriteOrder::new();
        assert!(o.save(2, Arc::new(22), |_| false).is_none());
        assert!(o.save(1, Arc::new(11), |_| panic!("stale write")).is_none());
        assert_eq!(*o.save(3, Arc::new(22), |_| true).unwrap(), 22);
    }
}
