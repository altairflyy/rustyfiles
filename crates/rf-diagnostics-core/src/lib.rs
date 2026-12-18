//! Small, platform-independent diagnostic bridge. The application installs a numeric event sink;
//! libraries do not write logs or depend on the Windows platform layer. No payload may contain user text.
use std::cell::Cell;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Signal {
    Begin { site: u64, id: u64, parent: u64, arg: u64 },
    End { site: u64, id: u64, elapsed_us: u64, outcome: u64 },
    Point { site: u64, a: u64, b: u64, c: u64 },
}

pub type Sink = fn(Signal);
static SINK: OnceLock<Sink> = OnceLock::new();
static NEXT: AtomicU64 = AtomicU64::new(1);
thread_local! { static CURRENT: Cell<u64> = const { Cell::new(0) }; }

pub fn set_sink(sink: Sink) -> bool { SINK.set(sink).is_ok() }
pub fn enabled() -> bool { SINK.get().is_some() }
pub fn current_span() -> u64 { CURRENT.try_with(|c| c.get()).unwrap_or(0) }

pub fn point(site: u64, a: u64, b: u64, c: u64) {
    if let Some(sink) = SINK.get() { sink(Signal::Point { site, a, b, c }); }
}

/// Synchronous scopes only: !Send prevents inadvertently carrying thread-local context across
/// executors. Async code uses points with its own operation ID instead.
#[must_use]
pub struct Span {
    id: u64,
    parent: u64,
    site: u64,
    start: Option<Instant>,
    outcome: u64,
    _thread: std::marker::PhantomData<std::rc::Rc<()>>,
}
impl Span {
    pub fn id(&self) -> u64 { self.id }
    /// 0 unknown; 1 success; 2 cancelled/negative; 3 failed.
    pub fn outcome(&mut self, value: u64) { self.outcome = value; }
}
impl Drop for Span {
    fn drop(&mut self) {
        if let Some(start) = self.start {
            if let Some(sink) = SINK.get() {
                sink(Signal::End { site: self.site, id: self.id, elapsed_us: start.elapsed().as_micros() as u64, outcome: self.outcome });
            }
            let _ = CURRENT.try_with(|c| c.set(self.parent));
        }
    }
}

pub fn span(site: u64, arg: u64) -> Span {
    let (id, parent, start) = if let Some(sink) = SINK.get() {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let parent = CURRENT.try_with(|c| c.replace(id)).unwrap_or(0);
        let start = Instant::now();
        sink(Signal::Begin { site, id, parent, arg });
        (id, parent, Some(start))
    } else { (0, 0, None) };
    Span { id, parent, site, start, outcome: 0, _thread: std::marker::PhantomData }
}

/// A result-producing synchronous call; preserves every return and records the outcome.
pub fn result<T, E>(site: u64, arg: u64, work: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    let mut trace = span(site, arg);
    let r = work();
    trace.outcome(if r.is_ok() { 1 } else { 3 });
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    static EVENTS: std::sync::Mutex<Vec<Signal>> = std::sync::Mutex::new(Vec::new());
    fn capture(e: Signal) { EVENTS.lock().unwrap().push(e); }
    #[test]
    fn nested_scopes_keep_identity_and_restore_parent() {
        assert!(set_sink(capture));
        let outer = span(100, 8);
        let root = outer.id();
        assert_ne!(root, 0);
        {
            let mut inner = span(101, 9);
            assert_ne!(inner.id(), root);
            point(102, 1, 2, 3);
            inner.outcome(1);
        }
        assert_eq!(current_span(), root);
        drop(outer);
        assert_eq!(current_span(), 0);
        let e = EVENTS.lock().unwrap();
        assert!(matches!(e[1], Signal::Begin { parent, .. } if parent == root));
        assert!(matches!(e[3], Signal::End { outcome: 1, .. }));
    }
}
