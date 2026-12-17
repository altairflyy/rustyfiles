# Windows companion for the experimental Flight Recorder. No elevation or network upload.
[CmdletBinding()]
param(
    [Parameter(Mandatory, Position=0)]
    [ValidateSet('Enable','Disable','Mark','Observe','Collect')]
    [string]$Mode,
    [string]$ConfigDir = $(if ($env:RUSTYFILES_CONFIG_DIR) { $env:RUSTYFILES_CONFIG_DIR } else { Join-Path $env:APPDATA 'rustyfiles' }),
    [string]$Token,
    [ValidateRange(0,86400)][int]$DurationSeconds = 0,
    [ValidateRange(250,5000)][int]$IntervalMs = 1000,
    [switch]$Qa,
    [switch]$IncludeRolling,
    [switch]$IncludeObserver,
    [switch]$IncludeEventLog,
    [switch]$IncludeCrashLog,
    [string]$EtwPath,
    [string[]]$EvidencePath,
    [string]$OutputPath
)

$ErrorActionPreference = 'Stop'
$root = [IO.Path]::GetFullPath($ConfigDir)
$diag = Join-Path $root 'diagnostics'
$flag = Join-Path $root 'flight-recorder.enabled'
$disabledFlag = Join-Path $root 'flight-recorder.disabled'
$request = Join-Path $diag 'capture.request'

function Initialize-Directory {
    [void][IO.Directory]::CreateDirectory($diag)
}
function New-FlagIfMissing([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        $handle = [IO.File]::Open($Path, [IO.FileMode]::CreateNew, [IO.FileAccess]::Write, [IO.FileShare]::Read)
        $handle.Dispose()
    }
}
function Assert-Token([string]$Value) {
    # Match exactly what the ASCII request and recorder accept, without case folding or a trailing newline.
    if ($Value -cnotmatch '\A[A-Za-z0-9_-]{1,64}\z') { throw 'Invalid incident token.' }
}
function Test-IncidentIdentity([string]$Name, [string]$Marker, $Report) {
    # The Rust writer uses a u32 PID and a u64 process start in both schema 1 and 2.
    # Do not let PowerShell coerce missing, fractional or string fields into IDs.
    $id = $Report.pid
    $start = $Report.process_start_unix_us
    if (($id -isnot [int] -and $id -isnot [long]) -or $id -le 0 -or $id -gt [uint32]::MaxValue -or
        ($start -isnot [int] -and $start -isnot [long] -and $start -isnot [bigint]) -or
        $start -le 0 -or $start -gt [uint64]::MaxValue -or
        $Report.phase -isnot [string] -or $Report.phase -cnotmatch '\A(before|after|automatic)\z') {
        return $false
    }
    # Automatic captures are the first half of a pair, stored as -before.json.
    $phase = if ($Report.phase -ceq 'automatic') { 'before' } else { $Report.phase }
    return $Name -ceq "incident-$Marker-$id-$start-$phase.json"
}
function Write-JsonLine([string]$Path, $Value) {
    $line = $Value | ConvertTo-Json -Compress -Depth 6
    [IO.File]::AppendAllText($Path, $line + [Environment]::NewLine, [Text.UTF8Encoding]::new($false))
}
function Get-SampleProcess($Process) {
    try {
        return [ordered]@{
            pid = $Process.Id
            name = $Process.ProcessName
            cpu_seconds = $Process.CPU
            working_set_bytes = $Process.WorkingSet64
            private_bytes = $Process.PrivateMemorySize64
            handles = $Process.HandleCount
        }
    } catch { return [ordered]@{pid = $Process.Id; unavailable = $true} }
}

switch ($Mode) {
    Enable {
        if ($Qa) {
            if (Test-Path -LiteralPath $disabledFlag -PathType Leaf) { Remove-Item -LiteralPath $disabledFlag }
            if ($env:RUSTYFILES_FLIGHT_RECORDER -ceq '0') {
                Write-Output 'The QA opt-out file was cleared, but RUSTYFILES_FLIGHT_RECORDER=0 still keeps recording off.'
            } elseif ($env:RUSTYFILES_FLIGHT_RECORDER -ceq '1' -or (Test-Path -LiteralPath $flag -PathType Leaf)) {
                Write-Output 'The QA opt-out file is clear. Extended recording is requested for the next start.'
            } else {
                Write-Output 'The QA opt-out file is clear. Local settings recording will start on the next launch of the QA build.'
            }
        } else {
            Initialize-Directory
            New-FlagIfMissing $flag
            if (Test-Path -LiteralPath $disabledFlag -PathType Leaf) {
                Write-Output 'Legacy opt-in file created; the QA opt-out file was NOT changed and wins on QA builds. Use Enable -Qa for QA.'
            } else {
                Write-Output 'Legacy opt-in requested for the next start. On QA builds RUSTYFILES_FLIGHT_RECORDER=0 still wins.'
            }
        }
    }
    Disable {
        if ($Qa) {
            [void][IO.Directory]::CreateDirectory($root)
            New-FlagIfMissing $disabledFlag
            Write-Output 'QA opt-out set (takes precedence over the legacy flag and environment =1). Restart the app, Dock, and DirectLook if running. Existing reports are untouched.'
        } else {
            if (Test-Path -LiteralPath $flag -PathType Leaf) { Remove-Item -LiteralPath $flag }
            Write-Output 'Legacy opt-in removed. This does NOT disable QA defaults or environment =1. For a QA build use Disable -Qa or the About page.'
        }
    }
    Mark {
        if ($Qa -and ((Test-Path -LiteralPath $disabledFlag -PathType Leaf) -or $env:RUSTYFILES_FLIGHT_RECORDER -ceq '0' -or
            ($env:RUSTYFILES_FLIGHT_RECORDER -cne '1' -and -not (Test-Path -LiteralPath $flag -PathType Leaf)))) {
            throw 'Manual markers need an active extended recorder. QA Settings mode uses rolling snapshots, not incident markers.'
        }
        Initialize-Directory
        if (-not $Token) { $Token = [Guid]::NewGuid().ToString('N') }
        Assert-Token $Token
        # The request remains available to all running app processes.
        $temp = Join-Path $diag ("request-" + [Guid]::NewGuid().ToString('N') + ".tmp")
        [IO.File]::WriteAllText($temp, $Token, [Text.Encoding]::ASCII)
        if ([IO.File]::Exists($request)) {
            # PowerShell binds $null to an empty backup path. Replace needs a real null to skip the backup.
            try { [IO.File]::Replace($temp, $request, [System.Management.Automation.Language.NullString]::Value) }
            finally { if ([IO.File]::Exists($temp)) { [IO.File]::Delete($temp) } }
        } else { [IO.File]::Move($temp, $request) }
        Write-Output $Token
    }
    Observe {
        Initialize-Directory
        # Foreground process identity only, not text, command lines, titles, paths or keys.
        # This process runs independently of RustyFiles and survives a RustyFiles crash.
        if (-not ('RfDiagnosticNative' -as [type])) {
            Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Collections.Generic;
using System.Threading;
public static class RfDiagnosticNative {
    [StructLayout(LayoutKind.Sequential)] struct POINT { public int x,y; }
    [StructLayout(LayoutKind.Sequential)] struct MSG {
        public IntPtr hwnd; public uint message; public UIntPtr wParam; public IntPtr lParam;
        public uint time; public POINT pt; public uint lPrivate;
    }
    delegate void WinEventProc(IntPtr hook, uint ev, IntPtr hwnd, int obj, int child, uint tid, uint time);
    [DllImport("user32.dll")] static extern IntPtr SetWinEventHook(uint min, uint max, IntPtr module, WinEventProc cb, uint pid, uint tid, uint flags);
    [DllImport("user32.dll")] static extern bool UnhookWinEvent(IntPtr hook);
    [DllImport("user32.dll")] static extern int GetMessageW(out MSG msg, IntPtr hwnd, uint min, uint max);
    [DllImport("user32.dll")] static extern bool PeekMessageW(out MSG msg, IntPtr hwnd, uint min, uint max, uint remove);
    [DllImport("user32.dll")] static extern bool PostThreadMessageW(uint tid, uint msg, UIntPtr w, IntPtr l);
    [DllImport("kernel32.dll")] static extern uint GetCurrentThreadId();
    public sealed class WindowEvent {
        public string utc {get;set;} public uint code {get;set;} public long hwnd {get;set;}
        public uint pid {get;set;} public uint tid {get;set;} public uint event_ms {get;set;}
    }
    static readonly Queue<WindowEvent> events = new Queue<WindowEvent>();
    static readonly WinEventProc callback = OnEvent;
    static readonly ManualResetEventSlim ready = new ManualResetEventSlim(false);
    static Thread worker;
    static volatile uint threadId;
    static volatile int hooks;
    static long dropped;
    public static int HookCount {get {return hooks;}}
    public static long Dropped {get {return Interlocked.Read(ref dropped);}}
    static void OnEvent(IntPtr hook, uint ev, IntPtr hwnd, int obj, int child, uint tid, uint time) {
        if (obj != 0 || child != 0 || hwnd == IntPtr.Zero) return;
        try {
            uint pid; GetWindowThreadProcessId(hwnd, out pid);
            var e = new WindowEvent {utc=DateTime.UtcNow.ToString("o"), code=ev, hwnd=hwnd.ToInt64(), pid=pid, tid=tid, event_ms=time};
            if (!Monitor.TryEnter(events)) { Interlocked.Increment(ref dropped); return; }
            try { if (events.Count >= 2048) {events.Dequeue(); Interlocked.Increment(ref dropped);} events.Enqueue(e); }
            finally {Monitor.Exit(events);}
        } catch {Interlocked.Increment(ref dropped);}
    }
    public static WindowEvent[] Drain() {lock(events) {var a=events.ToArray(); events.Clear(); return a;}}
    static void Run() {
        var active = new List<IntPtr>();
        try {
            MSG msg; PeekMessageW(out msg, IntPtr.Zero, 0, 0, 0);
            threadId=GetCurrentThreadId();
            // Foreground, move/size start/end and minimize start/end; no text or input hook.
            foreach (uint code in new uint[]{3,10,11,22,23}) {
                IntPtr h=SetWinEventHook(code,code,IntPtr.Zero,callback,0,0,2);
                if (h!=IntPtr.Zero) active.Add(h);
            }
            hooks=active.Count; ready.Set();
            while(GetMessageW(out msg, IntPtr.Zero,0,0)>0) {}
        } finally {foreach(IntPtr h in active) UnhookWinEvent(h); hooks=0; threadId=0; ready.Set();}
    }
    public static void Start() {
        if(worker!=null && worker.IsAlive) return;
        ready.Reset(); worker=new Thread(Run); worker.IsBackground=true; worker.Start(); ready.Wait(2000);
    }
    public static void Stop() {
        if(threadId!=0) PostThreadMessageW(threadId,18,UIntPtr.Zero,IntPtr.Zero);
        if(worker!=null) worker.Join(1000);
    }
    [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
    [DllImport("user32.dll")] public static extern IntPtr GetShellWindow();
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
}
'@
        }
        $session = [Guid]::NewGuid().ToString('N')
        $path = Join-Path $diag "observer-$session.jsonl"
        $old = Join-Path $diag "observer-$session.old.jsonl"
        $clock = [Diagnostics.Stopwatch]::StartNew()
        Write-Output "Observing until Ctrl+C or configured duration: $path"
        [RfDiagnosticNative]::Start()
        try {
        while ($DurationSeconds -eq 0 -or $clock.Elapsed.TotalSeconds -lt $DurationSeconds) {
            $foreground = [RfDiagnosticNative]::GetForegroundWindow()
            [uint32]$foregroundPid = 0
            $foregroundTid = [RfDiagnosticNative]::GetWindowThreadProcessId($foreground, [ref]$foregroundPid)
            $frontProcess = if ($foregroundPid -ne 0) { Get-Process -Id $foregroundPid -ErrorAction SilentlyContinue }
            $core = @(Get-Process -Name 'rustyfiles','directlook','explorer','dwm','rustyfiles-shellguard','rustyfiles-elevated','rustyfiles-launcher' -ErrorAction SilentlyContinue |
                ForEach-Object { Get-SampleProcess $_ })
            $name = if ($frontProcess) { $frontProcess.ProcessName } else { $null }
            $sample = [ordered]@{
                utc = [DateTimeOffset]::UtcNow.ToString('o')
                elapsed_ms = $clock.ElapsedMilliseconds
                foreground_hwnd = $foreground.ToInt64()
                foreground_pid = $foregroundPid
                foreground_tid = $foregroundTid
                foreground_process = $name
                shell_hwnd = [RfDiagnosticNative]::GetShellWindow().ToInt64()
                processes = $core
                win_event_hooks = [RfDiagnosticNative]::HookCount
                win_event_dropped = [RfDiagnosticNative]::Dropped
                window_events = @([RfDiagnosticNative]::Drain())
            }
            if ((Test-Path -LiteralPath $path) -and (Get-Item -LiteralPath $path).Length -ge 8MB) {
                Move-Item -LiteralPath $path -Destination $old -Force
            }
            Write-JsonLine $path $sample
            Start-Sleep -Milliseconds $IntervalMs
        }
        } finally { [RfDiagnosticNative]::Stop() }
    }
    Collect {
        Initialize-Directory
        if (-not $Token -and (Test-Path -LiteralPath $request)) { $Token = [IO.File]::ReadAllText($request).Trim() }
        if ($Token) { Assert-Token $Token }
        if (-not $Token -and -not $IncludeRolling) { throw 'Mark an incident or use -IncludeRolling for a crash checkpoint.' }
        $files = @()
        if ($Token) {
            # Tokens can contain hyphens. A prefix match would mix separate incidents
            # and could pair a before snapshot with a different token's after snapshot.
            $reportName = '\Aincident-' + [regex]::Escape($Token) + '-[0-9]+-[0-9]+-(before|after)\.json\z'
            $files += @(Get-ChildItem -LiteralPath $diag -File -Filter "incident-$Token-*.json" |
                Where-Object { $_.Name -cmatch $reportName })
        }
        if ($IncludeRolling) { $files += @(Get-ChildItem -LiteralPath $diag -File -Filter 'rolling-*.json') }
        if ($IncludeObserver) {
            # Include only the most recently written observer session and its rotated companion.
            $latest = Get-ChildItem -LiteralPath $diag -File -Filter 'observer-*.jsonl' |
                Where-Object { $_.Name -notlike '*.old.jsonl' } | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1
            if ($latest) {
                $files += $latest
                $rotated = Join-Path $diag ($latest.BaseName + '.old.jsonl')
                if (Test-Path -LiteralPath $rotated) { $files += Get-Item -LiteralPath $rotated }
            }
        }
        if (-not $files.Count) { throw 'No reports found. Ensure the instrumented app is running and the marker has been processed.' }
        $staging = Join-Path ([IO.Path]::GetTempPath()) ("rf-incident-" + [Guid]::NewGuid().ToString('N'))
        [void][IO.Directory]::CreateDirectory($staging)
        try {
            foreach ($f in $files) { Copy-Item -LiteralPath $f.FullName -Destination $staging }
            $eventLogState = 'not_requested'
            if ($IncludeEventLog) {
                $incident = $files | Where-Object { $_.Name -like '*-before.json' } | Sort-Object LastWriteTimeUtc | Select-Object -First 1
                $center = if ($incident) { $incident.LastWriteTimeUtc } else { [DateTime]::UtcNow }
                $from = $center.AddMinutes(-2)
                $until = $center.AddSeconds(30)
                $eventLogState = 'queried_best_effort'
                $logPath = Join-Path $staging 'windows-events.jsonl'
                foreach ($log in @('Application','System')) {
                    $ids = if ($log -eq 'Application') { @(1000,1001,1002) } else { @(1,42,107,4101) }
                    try {
                        $events = Get-WinEvent -FilterHashtable @{LogName=$log; Id=$ids; StartTime=$from; EndTime=$until} -MaxEvents 500 -ErrorAction Stop
                        foreach ($e in $events) {
                            if ($log -eq 'Application') {
                                $relevant = @($e.Properties | Where-Object { $_.Value -is [string] -and $_.Value -match '(?i)(rustyfiles|explorer|dwm|rustyfiles-shellguard)\.exe' }).Count -gt 0
                                if (-not $relevant) { continue }
                            } elseif ($e.ProviderName -notmatch '^(Display|Microsoft-Windows-Kernel-Power|Microsoft-Windows-Power-Troubleshooter)$') { continue }
                            # Never export the free-form event message or payload.
                            Write-JsonLine $logPath ([ordered]@{utc=$e.TimeCreated.ToUniversalTime().ToString('o'); log=$log; provider=$e.ProviderName; id=$e.Id; level=$e.Level})
                        }
                    } catch { $eventLogState = 'partial_or_no_matching_events' }
                }
            }
            # Attach potentially sensitive evidence only when explicitly selected by the operator.
            $evidence = @()
            if ($IncludeCrashLog) {
                $crash = Join-Path $root 'crash.log'
                if (Test-Path -LiteralPath $crash -PathType Leaf) { $evidence += $crash }
            }
            if ($EtwPath) {
                if ([IO.Path]::GetExtension($EtwPath) -ine '.etl') { throw 'EtwPath must name an ETL file.' }
                $evidence += $EtwPath
            }
            foreach ($p in $EvidencePath) {
                if ([IO.Path]::GetExtension($p) -notin @('.png','.jpg','.jpeg','.webp','.dmp')) { throw 'Evidence must be an explicitly selected image or dump.' }
                $evidence += $p
            }
            $i=0
            foreach ($p in $evidence) {
                $i++
                $item=Get-Item -LiteralPath $p
                if ($item.PSIsContainer) { throw 'Evidence must be a file.' }
                Copy-Item -LiteralPath $item.FullName -Destination (Join-Path $staging ("evidence-"+$i+$item.Extension))
            }
            $reports=@()
            $parseFailures=@()
            $identityFailures=@()
            foreach ($f in @(Get-ChildItem -LiteralPath $staging -File -Filter '*.json')) {
                try {
                    $json = Get-Content -LiteralPath $f.FullName -Raw
                    $r = $json | ConvertFrom-Json
                    # A single-element JSON array can be unwrapped by ConvertFrom-Json.
                    if ($f.Name -clike 'incident-*' -and
                        ($json -notmatch '\A\s*\{' -or !(Test-IncidentIdentity $f.Name $Token $r))) {
                        $identityFailures += $f.Name
                        continue
                    }
                    $reports += [ordered]@{file=$f.Name; schema=$r.schema; pid=$r.pid; process_start_unix_us=$r.process_start_unix_us;
                        phase=$r.phase; commit=$r.commit; retained=@($r.events).Count; dropped=$r.dropped_total;
                        overwritten=$r.overwritten_total; busy_slots=$r.busy_slots; history_span_us=$r.history_span_us; observed=$r.observed}
                } catch { $parseFailures += $f.Name }
            }
            $pairs=@()
            # The reports are ordered dictionaries: named properties can group all
            # entries under a null key. Read both keys explicitly, including PID reuse.
            foreach ($g in @($reports | Where-Object {$_.file -like 'incident-*'} | Group-Object -Property { $_.pid }, { $_.process_start_unix_us })) {
                $before=@($g.Group | Where-Object {$_.file -like '*-before.json'}).Count -gt 0
                $after=@($g.Group | Where-Object {$_.file -like '*-after.json'}).Count -gt 0
                $pairs += [ordered]@{pid=$g.Group[0].pid; process_start_unix_us=$g.Group[0].process_start_unix_us; before=$before; after=$after}
            }
            $manifest = [ordered]@{
                schema=2; token=$Token; collected_utc=[DateTimeOffset]::UtcNow.ToString('o')
                windows_version=[Environment]::OSVersion.Version.ToString()
                architecture=$env:PROCESSOR_ARCHITECTURE
                event_log=$eventLogState
                includes_rolling=@($files | Where-Object {$_.Name -like 'rolling-*.json'}).Count -gt 0
                requested_rolling=[bool]$IncludeRolling
                includes_observer=@($files | Where-Object {$_.Name -like 'observer-*'}).Count -gt 0
                requested_observer=[bool]$IncludeObserver
                reports=$reports; parse_failures=$parseFailures; identity_failures=$identityFailures; incident_pairs=$pairs
                coverage_note='Pairs cover reporting processes only; an absent process or provider may be uninstrumented or unavailable.'
                explicit_evidence_count=$evidence.Count
                files=@(Get-ChildItem -LiteralPath $staging -File | Select-Object -ExpandProperty Name)
            }
            $manifest | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath (Join-Path $staging 'manifest.json') -Encoding UTF8
            if (-not $OutputPath) {
                $label = if ($Token) { $Token } else { [Guid]::NewGuid().ToString('N') }
                $OutputPath = Join-Path $diag "rustyfiles-incident-$label.zip"
            }
            if (Test-Path -LiteralPath $OutputPath) { throw 'Output archive already exists; choose a different -OutputPath.' }
            Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $OutputPath
            Write-Output ([IO.Path]::GetFullPath($OutputPath))
        } finally { Remove-Item -LiteralPath $staging -Recurse -Force }
    }
}
