//! Bounded, local diagnostic history. Producers never wait for the writer or perform disk I/O.
//! The hook records only shortcut decisions, never arbitrary keys, text or window titles.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

mod budget;
mod coalesce;
pub mod policy;
use coalesce::FlushState;
use policy::Decision;

const CAPACITY: usize = 65_536;
const SETTINGS_CAPACITY: usize = 4_096;
const SETTINGS_COALESCE: Duration = Duration::from_secs(2);
const SETTINGS_RETENTION_TICK: Duration = Duration::from_secs(3600);
const LANES: usize = 4;
const KINDS: usize = 44;
const HISTORY_US: u64 = 120_000_000;
const AFTER: Duration = Duration::from_secs(30);
const CHECKPOINT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
#[repr(u64)]
pub enum Kind {
    HookDecision = 1, Posted, Dispatched, UiReceived, Heartbeat, Reinstall,
    Install, QueueLost, Foreground, WindowEvent, SwitcherOpen, SwitcherItem,
    SwitcherSelection, SwitcherClose, ActivationStart, ActivationCall,
    ActivationEnd, UiStall, Incident, SwitcherEffect,
    Operation, TransferPlan, TransferResult, Undo, Resources, ShellWindow,
    SpanBegin, SpanEnd, Navigation, Listing, Watch, Search, Drag, Settings,
    Glass, GlassLook, GlassFrame, Dock, Preview, Update, Panic, QueueWait, Detail, CorePoint,
}

fn name(code: u64) -> &'static str {
    match code {
        1 => "hook_decision", 2 => "posted", 3 => "dispatched", 4 => "ui_received",
        5 => "heartbeat", 6 => "reinstall", 7 => "install", 8 => "queue_lost",
        9 => "foreground_sample", 10 => "window_event", 11 => "switcher_open",
        12 => "switcher_item", 13 => "switcher_selection", 14 => "switcher_close",
        15 => "activation_start", 16 => "activation_call", 17 => "activation_end",
        18 => "ui_stall", 19 => "incident", 20 => "switcher_effect",
        21 => "operation", 22 => "transfer_plan", 23 => "transfer_result", 24 => "undo",
        25 => "resources", 26 => "shell_window", 27 => "span_begin", 28 => "span_end",
        29 => "navigation", 30 => "listing", 31 => "watch", 32 => "search", 33 => "drag",
        34 => "settings", 35 => "glass", 36 => "glass_look", 37 => "glass_frame",
        38 => "dock", 39 => "preview", 40 => "update", 41 => "panic", 42 => "queue_wait", 43 => "detail", 44 => "core_point", _ => "unknown",
    }
}

struct Slot {
    busy: AtomicBool,
    seq: AtomicU64,
    fields: [AtomicU64; 8],
}
const _: () = assert!(std::mem::size_of::<Slot>() * SETTINGS_CAPACITY <= 384 * 1024);
impl Slot {
    fn new() -> Self {
        Self { busy: AtomicBool::new(false), seq: AtomicU64::new(0), fields: std::array::from_fn(|_| AtomicU64::new(0)) }
    }
    fn claim(&self) -> bool {
        self.busy.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }
    fn release(&self) {
        self.busy.store(false, Ordering::Release);
    }
}

#[derive(Clone, Debug, Serialize)]
struct Event {
    seq: u64,
    elapsed_us: u64,
    tid: u64,
    event: &'static str,
    a: u64,
    b: u64,
    c: u64,
    d: u64,
    span: u64,
}

struct Recorder {
    epoch: Instant,
    unix_us: u64,
    commit: &'static str,
    mode: Decision,
    qa: bool,
    flush: FlushState,
    next: AtomicU64,
    dropped: AtomicU64,
    overwritten: AtomicU64,
    lane_next: [AtomicU64; LANES],
    seen: [AtomicU64; KINDS],
    slots: Box<[Slot]>,
}
impl Recorder {
    #[cfg(test)]
    fn new(capacity: usize) -> Self {
        Self::with_mode(capacity, "unknown", Decision::Full, false)
    }
    fn with_mode(capacity: usize, commit: &'static str, mode: Decision, qa: bool) -> Self {
        Self {
            epoch: Instant::now(),
            unix_us: SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_micros() as u64,
            commit,
            mode,
            qa,
            flush: FlushState::default(),
            next: AtomicU64::new(1),
            dropped: AtomicU64::new(0),
            overwritten: AtomicU64::new(0),
            lane_next: std::array::from_fn(|_| AtomicU64::new(0)),
            seen: std::array::from_fn(|_| AtomicU64::new(0)),
            slots: (0..capacity).map(|_| Slot::new()).collect::<Vec<_>>().into_boxed_slice(),
        }
    }
    fn elapsed(&self) -> u64 { self.epoch.elapsed().as_micros() as u64 }

    fn push(&self, kind: Kind, data: [u64; 4], tid: u64) {
        let seq = self.next.fetch_add(1, Ordering::Relaxed);
        let span = rf_diagnostics_core::current_span();
        self.seen[kind as usize - 1].fetch_add(1, Ordering::Relaxed);
        // Keep bursts of graphics or filesystem events from erasing keyboard/focus history.
        let lane = match kind {
            Kind::HookDecision | Kind::Posted | Kind::Dispatched | Kind::UiReceived | Kind::Heartbeat |
            Kind::Reinstall | Kind::Install | Kind::QueueLost | Kind::Foreground | Kind::WindowEvent |
            Kind::SwitcherOpen | Kind::SwitcherItem | Kind::SwitcherSelection | Kind::SwitcherClose |
            Kind::ActivationStart | Kind::ActivationCall | Kind::ActivationEnd | Kind::SwitcherEffect => 0,
            Kind::Glass | Kind::GlassLook | Kind::GlassFrame | Kind::Dock => 1,
            Kind::Operation | Kind::TransferPlan | Kind::TransferResult | Kind::Undo |
            Kind::Listing | Kind::Watch | Kind::Search | Kind::Drag => 2,
            _ => 3,
        };
        let slot = if self.mode == Decision::Settings || self.slots.len() < LANES * 16 {
            &self.slots[(seq % self.slots.len() as u64) as usize]
        } else {
            let width = self.slots.len() / LANES;
            let index = self.lane_next[lane].fetch_add(1, Ordering::Relaxed) as usize % width;
            &self.slots[lane * width + index]
        };
        if !slot.claim() {
            self.dropped.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // A preempted producer must never overwrite a later generation of this slot.
        if slot.seq.load(Ordering::Relaxed) < seq {
            if slot.seq.load(Ordering::Relaxed) != 0 { self.overwritten.fetch_add(1, Ordering::Relaxed); }
            let values = [self.elapsed(), tid, kind as u64, data[0], data[1], data[2], data[3], span];
            for (field, value) in slot.fields.iter().zip(values) {
                field.store(value, Ordering::Relaxed);
            }
            slot.seq.store(seq, Ordering::Relaxed);
        } else {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
        slot.release();
    }

    fn snapshot(&self) -> (Vec<Event>, usize) {
        self.snapshot_slots(&self.slots)
    }

    /// Check again after checkpoint I/O: Alt+Tab decisions may arrive while writing.
    /// Only the first lane contains HookDecision; tiny recorders share all slots.
    fn routing_events(&self) -> Vec<Event> {
        let n = self.slots.len();
        let end = if n < LANES * 16 { n } else { n / LANES };
        self.snapshot_slots(&self.slots[..end]).0
    }

    fn snapshot_slots(&self, slots: &[Slot]) -> (Vec<Event>, usize) {
        let cutoff = self.elapsed().saturating_sub(HISTORY_US);
        let mut events = Vec::new();
        let mut busy = 0;
        for slot in slots {
            if !slot.claim() { busy += 1; continue; }
            let seq = slot.seq.load(Ordering::Relaxed);
            let [elapsed_us, tid, kind, a, b, c, d, span] = std::array::from_fn(|i| slot.fields[i].load(Ordering::Relaxed));
            slot.release();
            if seq != 0 && elapsed_us >= cutoff {
                events.push(Event { seq, elapsed_us, tid, event: name(kind), a, b, c, d, span });
            }
        }
        events.sort_unstable_by_key(|e| e.seq);
        (events, busy)
    }
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
static FULL: AtomicBool = AtomicBool::new(false);

/// Whether expensive probes, span building or shell sampling are allowed.
pub fn enabled() -> bool { FULL.load(Ordering::Relaxed) }

pub fn settings_enabled() -> bool { ACTIVE.load(Ordering::Relaxed) }

pub fn mode() -> Decision {
    if !settings_enabled() { return Decision::Disabled; }
    RECORDER.get().map_or(Decision::Disabled, |r| r.mode)
}

/// Suppresses producer and writer work in this process. Re-enabling is a next-start operation.
pub fn stop_current() {
    FULL.store(false, Ordering::Release);
    ACTIVE.store(false, Ordering::Release);
    if let Some(r) = RECORDER.get() {
        r.flush.wake();
    }
}

fn accepts(mode: Decision, kind: Kind) -> bool {
    mode == Decision::Full || (mode == Decision::Settings && matches!(kind, Kind::Settings))
}

/// Fixed-size payload, no formatting, allocations, locks that wait, or disk access on the producer.
#[inline]
pub fn record(kind: Kind, a: u64, b: u64, c: u64, d: u64) {
    if !settings_enabled() { return; }
    if let Some(r) = RECORDER.get() {
        if !accepts(r.mode,kind) { return; }
        let tid = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() };
        // Legacy full-mode event a=3 contains previous/next display-state bits.
        // The default profile retains only the fact that Settings::update ran.
        let data = if r.mode == Decision::Settings && a == 3 { [a, 0, 0, 0] } else { [a, b, c, d] };
        r.push(kind, data, u64::from(tid));
        if r.mode == Decision::Settings { r.flush.mark(); }
    }
}

pub use rf_diagnostics_core::{Span, span};
fn core_event(e: rf_diagnostics_core::Signal) {
    use rf_diagnostics_core::Signal;
    match e {
        Signal::Begin { site, id, parent, arg } => record(Kind::SpanBegin, site, id, parent, arg),
        Signal::End { site, id, elapsed_us, outcome } => record(Kind::SpanEnd, site, id, elapsed_us, outcome),
        Signal::Point { site, a, b, c } => record(Kind::CorePoint, site, a, b, c),
    }
}

/// A process-local, randomized opaque token for comparing paths without recording them.
pub fn path_token(path: &Path) -> u64 {
    use std::hash::BuildHasher;
    static HASH: OnceLock<std::collections::hash_map::RandomState> = OnceLock::new();
    if !enabled() { return 0; }
    HASH.get_or_init(std::collections::hash_map::RandomState::new).hash_one(path)
}

#[derive(Debug, Serialize)]
struct Finding {
    code: &'static str,
    first_seq: u64,
    last_seq: u64,
}

/// Detect observed pass/swallow transitions during one Alt hold, not an asserted native UI state.
fn findings(events: &[Event]) -> Vec<Finding> {
    let mut out = Vec::new();
    let mut previous: Option<(bool, u64)> = None;
    for e in events.iter().filter(|e| e.event == "hook_decision") {
        let down = e.b & 1 != 0;
        let alt = e.b & 2 != 0;
        let swallowed = e.b & 4 != 0;
        let excluded = e.b & (32 | 1024 | 2048 | 4096) != 0;
        if excluded { previous = None; continue; }
        if matches!(e.a, 0x12 | 0xA4 | 0xA5) && !down {
            previous = None;
        } else if e.a == 9 && down && alt {
            if let Some((before, first_seq)) = previous {
                if before != swallowed {
                    out.push(Finding { code: "ALT_TAB_ROUTING_CHANGED", first_seq, last_seq: e.seq });
                }
            }
            previous = Some((swallowed, e.seq));
        } else if !alt {
            previous = None;
        }
    }
    out
}

#[derive(Serialize)]
struct Snapshot<'a> {
    schema: u32,
    version: &'static str,
    commit: &'static str,
    coverage: &'static [&'static str],
    limitations: &'static [&'static str],
    pid: u32,
    process_start_unix_us: u64,
    captured_elapsed_us: u64,
    phase: &'a str,
    profile: &'a str,
    capacity: usize,
    dropped_total: u64,
    overwritten_total: u64,
    observed: std::collections::BTreeMap<&'static str, u64>,
    oldest_elapsed_us: Option<u64>,
    history_span_us: u64,
    busy_slots: usize,
    next_seq: u64,
    events: Vec<Event>,
    findings: Vec<Finding>,
}

fn save(r: &Recorder, path: &Path, phase: &str) -> std::io::Result<()> {
    let (events, busy_slots) = r.snapshot();
    let settings_only = r.mode == Decision::Settings;
    let findings = if settings_only { Vec::new() } else { findings(&events) };
    let oldest_elapsed_us = events.iter().map(|e| e.elapsed_us).min();
    let now = r.elapsed();
    let observed = (1..=KINDS).filter(|&i| !settings_only || i == Kind::Settings as usize)
        .map(|i| (name(i as u64), r.seen[i - 1].load(Ordering::Relaxed))).collect();
    let snap = Snapshot {
        schema: 2, version: env!("CARGO_PKG_VERSION"), commit: r.commit, pid: std::process::id(),
        coverage: if settings_only { &["settings_numeric_events"] } else { &["keyboard_shortcut_decisions", "hook_watchdog", "queue", "switcher_selection", "activation", "foreground_sampling", "dock_winevents_when_running", "ui_stalls_when_watched", "status_center", "fastcopy_summary", "undo_requests", "memory_and_shell_sampling", "glass_engine_transitions", "glass_look", "glass_present_samples", "glass_checkpoint", "navigation_tabs_listing_watch_search", "drag_drop", "settings", "com_queue", "delete_recycle", "archive_conversion", "preview_thumbnail_media", "network_ftp_sftp_nearby", "dock_taskbar_start_desktop", "volume_enumeration", "directlook_ipc", "update_panic", "causal_spans"] },
        limitations: &["not_all_external_events_observable", "no_etw", "external_observer_optional", "no_document_contents_or_window_titles", "bounded_history", "observed_counts_are_not_provider_health", "no_pixel_capture", "no_complete_cross_process_causality", "no_native_crash_dump"],
        process_start_unix_us: r.unix_us, captured_elapsed_us: now,
        phase, profile: if settings_only {"settings"} else {"full"}, capacity: r.slots.len(), dropped_total: r.dropped.load(Ordering::Relaxed),
        overwritten_total: r.overwritten.load(Ordering::Relaxed), observed, oldest_elapsed_us,
        history_span_us: oldest_elapsed_us.map_or(0, |t| now.saturating_sub(t)),
        busy_slots, next_seq: r.next.load(Ordering::Relaxed), events, findings,
    };
    budget::write_snapshot(path, settings_only, |w| {
        serde_json::to_writer(w, &snap).map_err(std::io::Error::other)?;
        if r.qa && !write_allowed(r,path) { return Err(std::io::ErrorKind::Interrupted.into()); }
        Ok(())
    })
}

fn token(dir: &Path) -> Option<String> {
    let path = dir.join("capture.request");
    if std::fs::metadata(&path).ok()?.len() > 128 { return None; }
    let raw = std::fs::read_to_string(path).ok()?;
    let t = raw.trim();
    (!t.is_empty() && t.len() <= 64 && t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then(|| t.to_owned())
}

/// Observes external foreground changes independently of the GPUI thread. HWND/PID only, no title or text.
fn sample_foreground() -> (u64, u64, u64) {
    use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        let tid = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        (hwnd.0 as usize as u64, u64::from(pid), u64::from(tid))
    }
}

fn write_allowed(r: &Recorder, path: &Path) -> bool {
    if !settings_enabled() { return false; }
    if r.qa && path.parent().and_then(Path::parent).is_some_and(|p|
        policy::from_config(p,true) == Decision::Disabled) {
        stop_current();
        return false;
    }
    true
}

fn save_report(r: &Recorder, path: &Path, phase: &str) {
    if !write_allowed(r,path) { return; }
    if let Err(e) = save(r, path, phase) {
        if !matches!(e.kind(),std::io::ErrorKind::WouldBlock|std::io::ErrorKind::Interrupted) {
            log::warn!("flight recorder: snapshot skipped: {e}");
        }
    }
}

fn resources() {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows::Win32::System::Threading::GetCurrentProcess;
    let mut system = MEMORYSTATUSEX::default();
    system.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    let mut process = PROCESS_MEMORY_COUNTERS::default();
    process.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    let cb = process.cb;
    let system_ok = unsafe { GlobalMemoryStatusEx(&mut system) }.is_ok();
    let process_ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut process, cb) }.as_bool();
    record(Kind::Resources, if process_ok { process.WorkingSetSize as u64 } else { u64::MAX },
        if process_ok { process.PagefileUsage as u64 } else { u64::MAX },
        if system_ok { system.ullAvailPhys } else { u64::MAX },
        if system_ok { u64::from(system.dwMemoryLoad) } else { u64::MAX });
}

fn settings_worker(dir: PathBuf, r: &'static Recorder) {
    let path = dir.join(format!("rolling-{}-{}.json", std::process::id(), r.unix_us));
    r.flush.run(SETTINGS_COALESCE,SETTINGS_RETENTION_TICK,
        ||write_allowed(r,&path),
        ||{let _=budget::maintain(&dir);},
        ||save_report(r,&path,"rolling"));
}

fn worker(dir: PathBuf, r: &'static Recorder) {
    let id = format!("{}-{}", std::process::id(), r.unix_us);
    let mut last_request = token(&dir);
    let mut pending = Vec::<(String, Instant)>::new();
    let mut checkpoint = Instant::now() - CHECKPOINT;
    let mut previous = None;
    let mut shell = None;
    let mut last_finding = 0;
    let mut auto_count = 0;
    while settings_enabled() {
        let foreground = sample_foreground();
        if previous != Some(foreground) {
            record(Kind::Foreground, foreground.0, foreground.1, foreground.2, 0);
            previous = Some(foreground);
        }
        let shell_now = unsafe { windows::Win32::UI::WindowsAndMessaging::GetShellWindow() }.0 as usize as u64;
        if shell != Some(shell_now) {
            record(Kind::ShellWindow, shell_now, shell.unwrap_or(0), 0, 0);
            shell = Some(shell_now);
        }
        if checkpoint.elapsed() >= CHECKPOINT {
            resources();
            crate::glass::diagnostic_checkpoint();
            save_report(r, &dir.join(format!("rolling-{id}.json")), "rolling");
            let events = r.routing_events();
            if let Some(f) = findings(&events).last().filter(|f| f.last_seq > last_finding) {
                last_finding = f.last_seq;
                if auto_count < 8 && pending.len() < 4 {
                    let request = format!("auto-{}", f.last_seq);
                    record(Kind::Incident, f.last_seq, 1, 0, 0);
                    save_report(r, &dir.join(format!("incident-{request}-{id}-before.json")), "automatic");
                    pending.push((request, Instant::now() + AFTER));
                    auto_count += 1;
                }
            }
            checkpoint = Instant::now();
        }
        if let Some(request) = token(&dir) {
            if last_request.as_ref() != Some(&request) {
                record(Kind::Incident, 0, 0, 0, 0);
                save_report(r, &dir.join(format!("incident-{request}-{id}-before.json")), "before");
                if pending.len() < 4 { pending.push((request.clone(), Instant::now() + AFTER)); }
                last_request = Some(request);
            }
        }
        pending.retain(|(request, deadline)| {
            if Instant::now() < *deadline { return true; }
            save_report(r, &dir.join(format!("incident-{request}-{id}-after.json")), "after");
            false
        });
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// QA defaults to lightweight settings; the legacy enable flag explicitly requests Full.
pub fn start(config: &Path, commit: &'static str, qa: bool) {
    let mode = policy::from_config(config,qa);
    if mode == Decision::Disabled { return; }
    let dir = config.join("diagnostics");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        log::warn!("flight recorder: cannot create output directory: {e}");
        return;
    }
    let size = if mode == Decision::Settings { SETTINGS_CAPACITY } else { CAPACITY };
    if RECORDER.set(Recorder::with_mode(size,commit,mode,qa)).is_err() { return; }
    let Some(r) = RECORDER.get() else { return; };
    ACTIVE.store(true,Ordering::Release);
    FULL.store(mode==Decision::Full,Ordering::Release);
    let thread = std::thread::Builder::new().name("rf-flight-recorder".into()).spawn(move || {
        if mode == Decision::Settings { settings_worker(dir,r); } else { worker(dir,r); }
    });
    if let Err(e) = thread {
        stop_current();
        log::warn!("flight recorder: worker failed: {e}");
        return;
    }
    if mode == Decision::Full {
        let _ = rf_diagnostics_core::set_sink(core_event);
        crate::glass::set_diagnostic_sink(glass_event);
    }
}

fn glass_event(kind: u8, data: [u64; 4]) {
    let event = match kind { 1 => Kind::GlassLook, 2 => Kind::GlassFrame, _ => Kind::Glass };
    record(event, data[0], data[1], data[2], data[3]);
}

#[cfg(test)]
mod routing_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn qa_settings_ring_and_wake_are_bounded_without_idle_flushes() {
        let r = Recorder::with_mode(SETTINGS_CAPACITY,"test",Decision::Settings,true);
        assert_eq!(r.slots.len(),4_096);
        assert!(std::mem::size_of_val(&*r.slots)<=384*1024);
        assert!(!r.flush.take());
        assert!(accepts(r.mode,Kind::Settings));
        assert!(!accepts(r.mode,Kind::Foreground));
        assert!(!accepts(r.mode,Kind::Glass));
        assert!(!accepts(r.mode,Kind::UiStall));
        for _ in 0..10_000 { r.flush.mark(); }
        assert!(r.flush.take());
        assert!(!r.flush.take());
    }

    #[test]
    fn ring_retains_latest_events_in_order() {
        let r = Recorder::new(4);
        for i in 0..10 { r.push(Kind::Posted, [i, 0, 0, 0], 1); }
        let (events, busy) = r.snapshot();
        assert_eq!(busy, 0);
        assert_eq!(events.iter().map(|e| e.a).collect::<Vec<_>>(), [6, 7, 8, 9]);
    }
    #[test]
    fn busy_graphics_lane_does_not_evict_keyboard_history() {
        let r = Recorder::new(64);
        r.push(Kind::HookDecision, [9, 3, 0, 0], 1);
        for i in 0..100 { r.push(Kind::Glass, [i, 0, 0, 0], 2); }
        assert!(r.snapshot().0.iter().any(|e| e.event == "hook_decision"));
        assert_eq!(r.seen[Kind::Glass as usize - 1].load(Ordering::Relaxed), 100);
        assert!(r.overwritten.load(Ordering::Relaxed) > 0);
    }
    #[test]
    fn contention_drops_instead_of_waiting() {
        let r = Recorder::new(4);
        assert!(r.slots[1].claim());
        r.push(Kind::Posted, [1, 0, 0, 0], 1);
        r.slots[1].release();
        assert_eq!(r.dropped.load(Ordering::Relaxed), 1);
        assert!(r.snapshot().0.is_empty());
    }
    #[test]
    fn routing_change_is_detected_without_a_logged_error() {
        let r = Recorder::new(16);
        r.push(Kind::HookDecision, [9, 3, 0, 0], 1);
        r.push(Kind::HookDecision, [9, 7, 1, 0], 1);
        r.push(Kind::HookDecision, [0xA4, 0, 1, 0], 1);
        r.push(Kind::HookDecision, [9, 3, 2, 0], 1);
        let f = findings(&r.snapshot().0);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].code, "ALT_TAB_ROUTING_CHANGED");
    }
}
