//! Lightweight worker scheduling. Producer wakeups are coalesced, and idle
//! maintenance is separate from snapshot publication.
use std::{
    sync::OnceLock,
    sync::atomic::{AtomicBool,Ordering},
    thread,
    time::{Duration,Instant},
};

#[derive(Default)]
pub(super) struct FlushState {
    dirty: AtomicBool,
    worker: OnceLock<thread::Thread>,
}
impl FlushState {
    pub(super) fn mark(&self) {
        if !self.dirty.swap(true,Ordering::Release) { self.wake(); }
    }
    pub(super) fn wake(&self) {
        if let Some(thread)=self.worker.get() { thread.unpark(); }
    }
    pub(super) fn take(&self)->bool { self.dirty.swap(false,Ordering::AcqRel) }

    pub(super) fn run(&self,coalesce:Duration,retention:Duration,mut allowed:impl FnMut()->bool,
        mut maintain:impl FnMut(),mut publish:impl FnMut())
    {
        let _=self.worker.set(thread::current());
        let mut last_maintenance=None::<Instant>;
        while allowed() {
            if last_maintenance.is_none_or(|t|t.elapsed()>=retention) {
                maintain();
                last_maintenance=Some(Instant::now());
            }
            if !self.take() {
                let elapsed=last_maintenance.map_or(Duration::ZERO,|t|t.elapsed());
                thread::park_timeout(retention.saturating_sub(elapsed));
                continue;
            }
            // The single batch is bounded even if events arrive continuously.
            thread::sleep(coalesce);
            self.take(); // new events after this point re-arm the scheduler
            if allowed() { publish(); }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc,atomic::AtomicUsize};

    #[test]
    fn actual_scheduler_coalesces_a_burst_and_never_publishes_idle() {
        let state=Arc::new(FlushState::default());
        let stop=Arc::new(AtomicBool::new(false));
        let flushes=Arc::new(AtomicUsize::new(0));
        let maintenance=Arc::new(AtomicUsize::new(0));
        let worker={
            let (state,stop,flushes,maintenance)=(state.clone(),stop.clone(),flushes.clone(),maintenance.clone());
            thread::spawn(move || {
                state.run(Duration::from_millis(40),Duration::from_millis(200),
                    ||!stop.load(Ordering::Acquire),
                    ||{maintenance.fetch_add(1,Ordering::Release);},
                    ||{flushes.fetch_add(1,Ordering::Release);});
            })
        };
        let bound=Instant::now()+Duration::from_secs(3);
        while maintenance.load(Ordering::Acquire)==0 && Instant::now()<bound {
            thread::sleep(Duration::from_millis(2));
        }
        assert_ne!(maintenance.load(Ordering::Acquire),0);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(flushes.load(Ordering::Acquire),0,"idle before first event");
        // One same-turn burst; worker's delay is much longer than these calls.
        for _ in 0..100 {state.mark();}
        let bound=Instant::now()+Duration::from_secs(3);
        while flushes.load(Ordering::Acquire)==0 && Instant::now()<bound {
            thread::sleep(Duration::from_millis(2));
        }
        thread::sleep(Duration::from_millis(300));
        assert_eq!(flushes.load(Ordering::Acquire),1,"one batch; idle maintenance is not a snapshot");
        assert!(maintenance.load(Ordering::Acquire)>=2);
        stop.store(true,Ordering::Release);
        state.wake();
        worker.join().unwrap();
        println!("100 events -> 1 snapshot; 400 ms idle -> 0 snapshots");
    }

    #[test]
    fn opt_out_during_the_pending_batch_prevents_publication() {
        let state=Arc::new(FlushState::default());
        let stop=Arc::new(AtomicBool::new(false));
        let flushes=Arc::new(AtomicUsize::new(0));
        state.mark();
        let worker = {
            let (state,stop,flushes)=(state.clone(),stop.clone(),flushes.clone());
            thread::spawn(move || state.run(Duration::from_millis(80),Duration::from_secs(2),
                ||!stop.load(Ordering::Acquire),||{},||{flushes.fetch_add(1,Ordering::Release);}))
        };
        thread::sleep(Duration::from_millis(10));
        stop.store(true,Ordering::Release);
        state.wake();
        worker.join().unwrap();
        assert_eq!(flushes.load(Ordering::Acquire),0);
    }
}
