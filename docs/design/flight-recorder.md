# Flight recorder (experimental, Windows)

Opt-in diagnostic instrumentation for behaviour, not just failures. This first increment covers the keyboard layer, switcher, activation, foreground and shell events from Windows, UI stalls, operation lifecycle, fastcopy summaries, undo requests and memory pressure. It does not change window selection or key routing. No new dependencies.

## Capture

Create an empty file named flight-recorder.enabled in the settings folder (normally %APPDATA%\rustyfiles), or start the application with RUSTYFILES_FLIGHT_RECORDER=1. Restart the instrumented build including its Dock. For an isolated test use RUSTYFILES_CONFIG_DIR and RUSTYFILES_MULTI_INSTANCE=1.

When a behaviour is unwanted, write a new alphanumeric token into diagnostics\capture.request in the settings folder. Each running instrumented process observes it, writes incident-TOKEN-PID-START-before.json, and writes a second snapshot about 30 seconds later. Up to four post-captures are pending per process. The rolling-PID-START.json file is refreshed about every five seconds, so the last checkpoint survives an app crash; the final seconds can be lost. Send only the relevant report files manually. Deleting the flag and restarting disables collection. Automatic captures are limited to eight per process and share the four pending post-capture slots. A best-effort retention pass removes reports older than seven days or older than ten minutes when there are more than 128 files. Recent files can exceed that soft cap; remove unneeded reports manually.

The ring has 65,536 fixed slots per process, divided into four independent lanes (keyboard/window routing, graphics, file operations and other activity). It holds at most 120 seconds, potentially less during heavy use. A producer never waits for a slot: contention drops an event. Snapshot metadata reports drops, busy slots, sequence numbers and clock anchors; timestamps are monotonic within a process, with an approximate UTC anchor for cross-process correlation. The worker samples foreground HWND/PID/TID every 100 ms independently of GPUI. The existing dock WinEvent hook adds foreground/minimize/move events it receives. Neither observes every Windows transition; the worker also samples shell HWND and system/process memory. No ETW in the application yet. An optional standalone PowerShell observer can survive app crashes (below).

No ordinary typed keys, window titles, clipboard data, document contents, paths or screenshots are recorded. Reports contain transient window handles and process/thread IDs. No network upload.

## Schema 2 (extends schema 1)

All event data are numeric. Each has a sequence, elapsed microseconds, producer thread ID, event name and fields a/b/c/d. Group by process start and PID; compare elapsed times within that process. Sequence is reservation order, not a proof of causal ordering between threads.

- hook_decision: virtual key (Alt/Alt+Tab only); b flags: down=1, Alt=2, swallowed=4, stale=8, standing down=16, log-only=32, given up=64, open before=128, open after=256, setting on=512, late=1024, Ctrl=2048, injected=4096; c chord sequence.
- posted/dispatched/ui_received: a encoded Posted (see winkey/queue.rs); upper 16 bits are chord sequence for chord effects.
- heartbeat: actual tracked bits, believed tracked bits, hook counter, canary counter. Tracked: Win=1, Alt=2.
- reinstall: reason enum (winkey/service.rs), clock ms, previous install count.
- install: success, whether Alt was already held.
- queue_lost: queue overflow reported by dispatcher.
- foreground_sample: HWND, PID, TID.
- window_event: WinEvent code, HWND, source TID, Windows event time in ms.
- switcher_open: previous foreground HWND, item count, selection index (u64::MAX means none), hooked flag; recorded before creating the popup.
- switcher_item: index, HWND, PID.
- switcher_selection: before index, after index, selected HWND, result (0 nothing, 1 redraw, 2 choose, 3 cancel, 4 close, 5 hover).
- switcher_effect: a=0, no active view for an incoming effect.
- switcher_close: reason (1 chosen, 2 cancelled, 3 lost foreground), target HWND.
- activation_start/end: target HWND; end b=Outcome (0 done, 1 gone, 2 flashed).
- activation_call: target HWND, call (1 restore, 2 switch_to, 3 set_foreground, 4 raise_attached, 5 flash), return flag for restore and set_foreground.
- ui_stall: microseconds late, longest microseconds. Automatically enabled in app contexts that start the existing stall watch, or explicitly via RUSTYFILES_TRACE_STALL=1.
- incident: manual marker (a=0), or automatic candidate (a=finding sequence, b=1).
- operation: Status Center operation ID, lifecycle stage (1 submitted, 2 worker started, 3 worker completed, 4 UI received result), result (1 success, 2 false, 3 error).
- transfer_plan: number of sources, jobs, conflicts, whole-source fallbacks.
- transfer_result: stage (1 execution summary: copied, failed, fallback counts; 2 verification: checked-pair count and bad count; 3 source removal: files, directories, success flag).
- undo: 1 undo or 2 redo, whether the corresponding stack had an operation.
- resources: process working set bytes, pagefile/commit bytes, available physical memory bytes, system memory load percent; u64::MAX means unavailable.
- shell_window: current and preceding shell HWND.

Snapshots include the build's existing Git commit stamp and explicit coverage/limitations.

Finding ALT_TAB_ROUTING_CHANGED means two observed Tab-down decisions changed between pass and swallow without an observed Alt release; it is a candidate for investigation, not proof the native picker opened or that the user held Alt throughout missing events. Injected, late, Ctrl and log-only events reset the comparison.

### Extended coverage
- Every event also carries the active synchronous span, where available. Span begin: site, span ID, parent span, argument; span end: site, ID, elapsed microseconds, outcome. Core point: site and three numeric arguments. The source at the recorded commit is the decoding reference for the numeric site IDs. Thread-local spans must not be held across an asynchronous suspension.
- Navigation, directory listing/watch, search, tabs, settings persistence, drag/drop, COM queue delay, file transfer/delete/recycle and undo, archive and conversion results, thumbnail cache decisions, preview and media commands, FTP/SFTP/nearby, dock/taskbar/start/desktop, volume enumeration, update and panic have instrumentation. These are selected lifecycle and decision sites, not every branch.
- Glass events include capture mode, attach/state/fallback, dark/tint override, freeze/cover, dock opacity and presentation checkpoints. Glass look holds four IEEE-754 f32 bit patterns (frost, tint, refraction, saturation). Glass code 13 = checkpoint window/state, 14 = window/backdrop luma bits. Glass frame b = present sequence, c = 1 for a checkpoint. Checkpoints use try-lock; missing data are not proof of absence.
- Observed counters count attempts, not successful delivery or provider health. Check retained history, overwritten_total, dropped_total, busy_slots, process identity and clock anchor. Zero observed events may mean an unused or uninstrumented path.
- Remaining gaps: per-item causality and every internal branch, native shellguard/elevation/dialog DLL instrumentation, full compositor/GPU scheduler and pixel visibility, automatic ETW, native hang/crash dumps, asynchronous/cross-process span propagation, hard disk budget and replay. No Windows integration or performance tests are claimed.

## Diagnose one Alt+Tab routing event locally

This is a routing check, not a reconstruction of what appeared on the screen. It reads only the exact, case-sensitive token's manual
**before** snapshots and does not create, copy or upload records. Run it against the same instrumented build that wrote the snapshots.

Example for an interactive Windows test with Explorer still running, using a fresh local test profile and two empty app windows:

1. Set the test profile in PowerShell, enable the recorder, and start the instrumented build including its Dock under that profile.
   In the test Dock settings turn on the RustyFiles switcher (`shell_own_switcher`). Leave any log-only environment override off.

       $env:RUSTYFILES_CONFIG_DIR = Join-Path $env:TEMP ('rf-alt-tab-' + [Guid]::NewGuid().ToString('N'))
       $env:RUSTYFILES_MULTI_INSTANCE = '1'
       .\scripts\flight-recorder.ps1 Enable

2. From a normal non-fullscreen window, press Alt+Tab **once** and release both keys. Within five seconds, mark the incident from
   PowerShell (use the mouse, not another Alt+Tab). Run the diagnosis after the before snapshot has appeared, usually within a second.

       $token = .\scripts\flight-recorder.ps1 Mark
       .\scripts\explain-flight-recorder-alt-tab.ps1 -Token $token -ExpectedRoute RustyFiles

   Use Windows as the expected route if the reported expectation is that RustyFiles should not intercept the key. If the hook is
   not installed, there may be no decision to interpret. Close the test app and Dock afterward; no change to the normal profile is needed.

- `status=observed` means a routing decision from this hook was retained and there is no detected ambiguity. `hook_route=RustyFiles`
  means the hook swallowed the key; `hook_route=Windows` means the hook passed it on. Neither says that a picker appeared.
- `status=non_observable` means the required manual capture or eligible hook decision was not retained. `status=uncertain` means competing
  events, incompatible snapshots or quality signals prevent a definitive match. `missing_evidence` names what to verify or capture
  next, not a root cause inferred from silence. A fresh token and one physical Alt+Tab minimize ambiguity.
- For a swallowed opening, the tool checks the bounded Open post/dispatch/UI stages using PID and process start from the matching
  snapshot and the chord ID. `switcher_open_attempt` is same-thread context just before window creation, not evidence that the window
  was created, visible or focused. Seeing no later stage does not prove that the stage failed. Confirm the picker manually in the
  isolated Windows reproduction; no screenshot, title, process name, file path or other evidence is added by the diagnosis.

The parser is exercised with synthetic snapshots by `scripts/test-flight-recorder-alt-tab.ps1`. This procedure is a proposed interactive
Windows check, not a claim that the hook or picker was tested on Windows.

## Independent Windows companion

From the repository on Windows, run:

    .\scripts\flight-recorder.ps1 Enable
    .\scripts\flight-recorder.ps1 Observe

Restart the instrumented app and Dock after Enable. Observe is optional, runs in its own PowerShell process until Ctrl+C (or -DurationSeconds), and needs no elevation. It samples foreground executable basename, PID, window handles, shell changes, and resource counters for RustyFiles/Explorer/DWM/shell guard, without collecting keys, titles, arguments or full paths. It also subscribes to foreground, move/size and minimize WinEvents on a dedicated message-pump thread. The sample reports installed hook count (maximum five), bounded queue drops and drained events. It rotates at 8 MiB with one older file per observer session. Old observer sessions are not pruned automatically; remove them when finished.

When something unwanted happens, in a second terminal:

    .\scripts\flight-recorder.ps1 Mark

After the before and after reports have appeared, collect a local archive:

    .\scripts\flight-recorder.ps1 Collect -IncludeObserver -IncludeEventLog

Collect matches the exact, case-sensitive incident token. For example, `-Token alt` never picks up incident snapshots from `alt-glass`. If you omit `-Token`, Collect reads the last marker. Optional extras such as rolling checkpoints and observer sessions are separate from that token filter.

The observer and Event Log options are explicit opt-ins. The latter queries bounded crash/hang, graphics-reset and power-event metadata around the marker; does not export event payloads or messages. Use -IncludeRolling for crash checkpoints. Inspect the resulting ZIP before sharing; foreground executable names can reveal which applications were in use. No upload is performed. Use -ConfigDir for an isolated configuration, and Disable to switch recording off on the next app start.

If the app crashes before it can save a report, a marker or `-IncludeRolling` still lets Collect preserve an explicitly requested observer session. In the manifest, `requested_rolling` records the switch; `includes_rolling` means the archive contains at least one rolling file. Check `parse_failures` for unreadable files.

The manifest lists per-process report identity, retained and lost counts, observed event counters and available before/after pairs. Missing pairs or absent providers are not silently treated as full coverage. The collector checks that each incident's numeric PID, process start and phase agree with its file name (an automatic snapshot uses the before suffix). Files listed in identity_failures remain unchanged in the ZIP but do not count as reports or contribute to incident_pairs.

Optional explicit evidence: `-IncludeCrashLog`, `-EtwPath C:\path\capture.etl` (an existing trace recorded separately, e.g. with Windows Performance Recorder), and `-EvidencePath C:\path\screenshot.png` (or an explicitly selected dump). These files can contain private information; inspect them before sharing. They are never automatically captured or uploaded. DirectLook starts the same opt-in recorder after acquiring its primary instance.

The companion has not been run on Windows in this implementation session. It does not replace ETW; hook delivery and sampled resource metrics are not proof of every external transition.
