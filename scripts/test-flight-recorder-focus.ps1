$ErrorActionPreference='Stop'
$root=Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$diag=Join-Path $root diagnostics
$null=[IO.Directory]::CreateDirectory($diag)
try {
 $path=Join-Path $diag 'incident-focus-100-1797508800000000-before.json'
 $ob=Join-Path $diag observer.jsonl
 $r=@{schema=2; phase='before';pid=100;process_start_unix_us=1797508800000000L;captured_elapsed_us=9900010;dropped_total=0;overwritten_total=0;busy_slots=0;events=@(
 @{event='foreground_sample';a=1;b=100;seq=1;elapsed_us=9000000},
 @{event='foreground_sample';a=2;b=202;seq=2;elapsed_us=9400000},
 @{event='incident';a=0;b=0;seq=3;elapsed_us=9900000})}
 [IO.File]::WriteAllText($ob,(@{window_events=@(@{code=3;pid=202;hwnd=2;utc='2026-12-17T12:00:09.350Z'})}|ConvertTo-Json -Compress -Depth 4))
 function Run($status,$observer='not_supplied',$missing=$null) {
   [IO.File]::WriteAllText($path,($r|ConvertTo-Json -Depth 4 -Compress))
   $p=@{Token='focus';ConfigDir=$root}
   if($observer -ne 'not_supplied'){$p.ObserverPath=$ob}
   $o=& "$PSScriptRoot/explain-flight-recorder-focus.ps1" @p|ConvertFrom-Json
   if(($missing -and $o.missing_evidence -ne $missing) -or $o.status -ne $status -or $o.observer -ne $observer -or $o.cause -ne 'unobserved'){throw ($o|ConvertTo-Json)}
 }
 Run observed destination_corroborated
 # The recorder emits foreground samples on change, not every poll. An old source can
 # precede a recent destination if ALL records between it and the marker survive in one start.
 $original=$r.events
 $r.coverage=@('foreground_sampling')
 $r.next_seq=5
 $r.oldest_elapsed_us=1000000
 $own=@{event='foreground_sample';a=1;b=100;seq=1;elapsed_us=1000000}
 $middle=@{event='resources';a=0;b=0;seq=2;elapsed_us=7000000}
 $external=@{event='foreground_sample';a=2;b=202;seq=3;elapsed_us=9400000}
 $mark=@{event='incident';a=0;b=0;seq=4;elapsed_us=9900000}
 $r.events=@($own,$middle,$external,$mark)
 Run observed destination_corroborated
 # Even if the loss counters are zero, a missing or duplicated sequence is not continuity.
 $r.events=@($own,$external,$mark); Run non_observable not_supplied retained_same_process_sequence
 # An unprovable older candidate in one recorder cannot identify a different, competing recorder.
 $competing=Join-Path $diag 'incident-focus-101-1797508800000002-before.json'
 $second=$r.Clone(); $second.pid=101; $second.process_start_unix_us=1797508800000002L
 $own2=$own.Clone(); $own2.b=101; $own2.elapsed_us=9000000
 $second.events=@($own2,$external,$mark)
 [IO.File]::WriteAllText($competing,($second|ConvertTo-Json -Depth 4 -Compress))
 Run uncertain
 [IO.File]::Delete($competing)
 $r.events=@($own,$middle,$middle,$external,$mark); Run non_observable not_supplied retained_same_process_sequence
 $r.events=@($own,$external,$middle,$mark); Run non_observable not_supplied retained_same_process_sequence
 $r.events=@($own,$middle,$external,$mark)
 $r.next_seq=4; Run non_observable not_supplied retained_same_process_sequence; $r.next_seq=5
 $r.oldest_elapsed_us=2000000; Run non_observable not_supplied retained_same_process_sequence; $r.oldest_elapsed_us=1000000
 $r.coverage=@('resources'); Run non_observable not_supplied retained_same_process_sequence; $r.coverage=@('foreground_sampling')
 $r.busy_slots=1; Run uncertain; $r.busy_slots=0
 $r.overwritten_total=1; Run uncertain; $r.overwritten_total=0
 $r.dropped_total=1; Run uncertain; $r.dropped_total=0
 # The destination must still be recent, and the same PID from a different start is not corroboration.
 $external.elapsed_us=4000000; Run non_observable; $external.elapsed_us=9400000
 $restart=Join-Path $diag 'incident-focus-100-1797508800000001-before.json'
 $second=$r.Clone(); $second.process_start_unix_us+=1; $second.events=@($mark)
 [IO.File]::WriteAllText($restart,($second|ConvertTo-Json -Depth 4 -Compress))
 Run non_observable not_supplied retained_same_process_sequence
 [IO.File]::Delete($restart)
 $r.events=$original
 Run observed
 [IO.File]::WriteAllText($ob,'{"window_events":[{"code":3,"pid":202,"hwnd":9,"utc":"2026-12-17T12:00:09.350Z"}]}')
 Run observed not_corroborated
 $r.dropped_total=1; Run uncertain
 $r.dropped_total=0
 $other=Join-Path $diag 'incident-focus-100-1797508800000001-before.json'
 $r.process_start_unix_us+=1
 [IO.File]::WriteAllText($other,($r|ConvertTo-Json -Depth 4 -Compress))
 $r.process_start_unix_us-=1
 Run uncertain
 # Split the two samples across process starts: they must not be joined.
 $complete=$r.events
 $r.process_start_unix_us+=1
 $r.events=@($complete[0],$complete[2])
 [IO.File]::WriteAllText($other,($r|ConvertTo-Json -Depth 4 -Compress))
 $r.process_start_unix_us-=1
 $r.events=@($complete[1],$complete[2])
 Run non_observable
 'PASS'
} finally {[IO.Directory]::Delete($root,$true)}
