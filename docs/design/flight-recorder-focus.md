# Explain one sampled foreground transition

Use a clean Windows profile with the opt-in Flight Recorder active. From a foreground RustyFiles
window, click an empty second app (not Alt+Tab), then mark promptly; use a delayed Mark from a separate
console if necessary so marking does not supply the transition. An optional observer can be started
before the reproduction. Run the analyzer on the recording profile without sharing its raw logs.

    .\scripts\explain-flight-recorder-focus.ps1 -Token $token
    .\scripts\explain-flight-recorder-focus.ps1 -Token $token -ObserverPath $localObserver

The tool looks for a recent destination and its immediately preceding retained foreground
sample before the manual marker in each exact before snapshot. It accepts a single transition from the recording process
to a different process. Missing evidence is non_observable; lost, invalid, or competing trace
evidence is uncertain. An optional observer foreground WinEvent can corroborate the destination
if PID and window handle match within 500 ms. The clocks and callback delivery are approximate:
this is corroboration, not event ordering or proof of who initiated activation. The cause always
remains unobserved, even when both providers agree. Output contains categorical results only.

Run the fixture with PowerShell: .\scripts\test-flight-recorder-focus.ps1. It does not open windows,
start an observer, or read real logs. Native Windows reproduction is separate.

The foreground producer emits a record only when its sampled state changes. Thus a source window
can have been stationary for more than five seconds. The destination must still be sampled within
five seconds of the manual marker. An older source is accepted only from the same before snapshot
(PID and recorder start), with foreground coverage, no loss, overwrite or busy slots, and an
unbroken ordered sequence of **all** recorder event numbers from source to marker. The required
records must still be in the original bounded capture; no extra polling or retention is enabled.
If the extended case lacks this evidence, `retained_same_process_sequence` reports what is missing.
This proves continuity of the retained sample stream, not that Windows never briefly switched
between polls. It does not identify an activation initiator.
