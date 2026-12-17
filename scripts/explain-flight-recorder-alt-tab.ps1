# Local, opt-in analysis of a single physical Alt+Tab reproduction. Does not collect or upload data.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Token,
    [Parameter(Mandatory)][ValidateSet('RustyFiles','Windows')][string]$ExpectedRoute,
    [string]$ConfigDir = $(if ($env:RUSTYFILES_CONFIG_DIR) { $env:RUSTYFILES_CONFIG_DIR } else { Join-Path $env:APPDATA 'rustyfiles' })
)
$ErrorActionPreference = 'Stop'
$ExpectedRoute = if ($ExpectedRoute -eq 'Windows') { 'Windows' } else { 'RustyFiles' }
if ($Token -cnotmatch '\A[A-Za-z0-9_-]{1,64}\z') { throw 'Invalid incident token.' }

function Is-Counter($Value) {
    return ($Value -is [int] -or $Value -is [long]) -and $Value -ge 0
}

$result = [ordered]@{
    status='non_observable'; expected_route=$ExpectedRoute; hook_route=$null; matches_expected=$null
    subsystem='keyboard_hook'; last_transition=$null; event_seq=$null
    missing_evidence='manual_before_snapshot'; hook_flags=@()
}
function Emit-Result { $result | ConvertTo-Json -Depth 3 -Compress }

$diag = Join-Path ([IO.Path]::GetFullPath($ConfigDir)) 'diagnostics'
if (!(Test-Path -LiteralPath $diag -PathType Container)) { Emit-Result; return }
$name = [regex]::new('\Aincident-' + [regex]::Escape($Token) + '-(?<pid>[0-9]+)-(?<start>[0-9]+)-before\.json\z')
$files = @(Get-ChildItem -LiteralPath $diag -File -Filter ('incident-' + $Token + '-*-before.json') |
    Where-Object { $name.IsMatch($_.Name) } | Select-Object -First 9)
if ($files.Count -eq 0) { Emit-Result; return }
if ($files.Count -gt 8) {
    $result.status = 'uncertain'; $result.missing_evidence = 'one_isolated_incident'
    Emit-Result; return
}

$candidates = @()
$incomplete = $false
$recordingLoss = $false
foreach ($file in $files) {
    $id = $name.Match($file.Name)
    try {
        # The recorder writes at most 65,536 fixed-size numeric records per snapshot.
        if ($file.Length -gt 32MB -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Not a bounded local snapshot.'
        }
        # ConvertFrom-Json in Windows PowerShell may unroll a single-element JSON array.
        $json = Get-Content -LiteralPath $file.FullName -Raw -Encoding UTF8
        if ($json -cnotmatch '\A[\x20\t\r\n]*\{') { throw 'Expected a JSON object.' }
        $r = $json | ConvertFrom-Json
        if ($r -isnot [pscustomobject] -or !(Is-Counter $r.schema) -or $r.schema -ne 2 -or $r.phase -isnot [string] -or $r.phase -cnotmatch '\Abefore\z' -or
            !(Is-Counter $r.pid) -or $r.pid -eq 0 -or $r.pid -gt [uint32]::MaxValue -or [string]$r.pid -cne $id.Groups['pid'].Value -or
            !(Is-Counter $r.process_start_unix_us) -or $r.process_start_unix_us -eq 0 -or
            [string]$r.process_start_unix_us -cne $id.Groups['start'].Value -or
            !(Is-Counter $r.captured_elapsed_us) -or $r.events -isnot [array] -or $r.events.Count -gt 65536) {
            throw 'Snapshot type, identity or capture time is missing or inconsistent.'
        }
        # Lost events in even a quiet report can hide a competing hook decision.
        if (!(Is-Counter $r.dropped_total) -or !(Is-Counter $r.overwritten_total) -or !(Is-Counter $r.busy_slots)) {
            $incomplete = $true
        } elseif ($r.dropped_total -gt 0 -or $r.overwritten_total -gt 0 -or $r.busy_slots -gt 0) {
            $recordingLoss = $true
        }
        $lower = [Math]::Max(0L, $r.captured_elapsed_us - 5000000L)
        $recent = [Collections.Generic.List[object]]::new()
        $hooks = [Collections.Generic.List[object]]::new()
        foreach ($e in $r.events) {
            if ($e.event -isnot [string] -or
                $e.event -cnotmatch '\A(hook_decision|posted|dispatched|ui_received|switcher_open|install|reinstall)\z') { continue }
            if (!(Is-Counter $e.elapsed_us)) { $incomplete = $true; continue }
            if ($e.elapsed_us -lt $lower -or $e.elapsed_us -gt $r.captured_elapsed_us) { continue }
            if (!(Is-Counter $e.seq) -or $e.seq -eq 0 -or !(Is-Counter $e.tid) -or $e.tid -eq 0) {
                $incomplete = $true; continue
            }
            # Validate the fields used below, not unrelated payloads (e.g. "no selection" is u64::MAX).
            if (($e.event -ceq 'hook_decision' -and (!(Is-Counter $e.a) -or !(Is-Counter $e.b) -or !(Is-Counter $e.c))) -or
                ($e.event -cin @('posted','dispatched','ui_received') -and !(Is-Counter $e.a)) -or
                ($e.event -ceq 'switcher_open' -and !(Is-Counter $e.d))) { $incomplete = $true; continue }
            $recent.Add($e)
            # A delayed callback's return was ignored by Windows; it is not a routing decision.
            if ($e.event -ceq 'hook_decision' -and $e.a -eq 9 -and ($e.b -band 3) -eq 3 -and ($e.b -band 7168) -eq 0) {
                $hooks.Add($e)
            }
        }
        foreach ($hook in $hooks) {
            $candidates += [pscustomobject]@{hook=$hook; recent=$recent}
        }
    } catch { $incomplete = $true }
}

if ($candidates.Count -ne 1) {
    if ($candidates.Count -gt 1) {
        $result.status = 'uncertain'; $result.missing_evidence = 'single_recent_physical_alt_tab'
    } elseif ($incomplete) {
        $result.status = 'uncertain'; $result.missing_evidence = 'readable_matching_snapshot'
    } elseif ($recordingLoss) {
        $result.status = 'uncertain'; $result.missing_evidence = 'complete_recent_hook_history'
    } else { $result.missing_evidence = 'retained_physical_alt_tab_hook_decision' }
    Emit-Result; return
}

$hit = $candidates[0]
$hook = $hit.hook
$incomplete = $incomplete -or $recordingLoss
$result.status = if ($incomplete) { 'uncertain' } else { 'observed' }
$result.last_transition = 'hook_decision'
$result.event_seq = $hook.seq
$result.hook_flags = @(
    if ($hook.b -band 8) { 'stale' }
    if ($hook.b -band 16) { 'stand_down' }
    if ($hook.b -band 32) { 'log_only' }
    if ($hook.b -band 64) { 'given_up' }
    if (($hook.b -band 512) -eq 0) { 'rustyfiles_switcher_off' }
)
$result.hook_route = if ($hook.b -band 4) { 'RustyFiles' } else { 'Windows' }
if ($incomplete) {
    $result.missing_evidence = 'complete_recent_hook_history'
    Emit-Result; return
}
$result.matches_expected = $result.hook_route -eq $ExpectedRoute
if ($result.hook_route -eq 'Windows') {
    $result.missing_evidence = 'native_picker_visibility'
    Emit-Result; return
}
if (($hook.b -band 384) -ne 256 -or $hook.c -eq 0 -or $hook.c -gt 65535) {
    $result.status = 'uncertain'; $result.matches_expected = $null; $result.missing_evidence = 'new_switcher_chord_open'
    Emit-Result; return
}

# A post may be timestamped before hook_decision; they share a source process and short-lived chord ID.
# Match only an Open code (0x20..0x23), not later chord effects with the same ID.
$near = @($hit.recent | Where-Object {
    $_.elapsed_us -ge ($hook.elapsed_us - 250000L) -and $_.elapsed_us -le ($hook.elapsed_us + 1000000L)
})
if (@($near | Where-Object { $_.event -cin @('install','reinstall') }).Count -gt 0) {
    $result.status = 'uncertain'; $result.matches_expected = $null
    $result.missing_evidence = 'unambiguous_keyboard_hook_epoch'
    Emit-Result; return
}
$opens = @($near | Where-Object {
    $_.event -cin @('posted','dispatched','ui_received') -and ($_.a -shr 16) -eq $hook.c -and
    ($_.a -band 65535) -in @(32,33,34,35)
})
$groups = @($opens | Group-Object -Property event)
if (@($groups | Where-Object { $_.Count -gt 1 }).Count -gt 0 -or
    @($opens | Select-Object -ExpandProperty a -Unique).Count -gt 1) {
    $result.status = 'uncertain'; $result.matches_expected = $null; $result.missing_evidence = 'unambiguous_open_stages'
    Emit-Result; return
}

$result.missing_evidence = 'matching_open_post'
$ui = $null
foreach ($stage in @('posted','dispatched','ui_received')) {
    $e = $opens | Where-Object { $_.event -ceq $stage }
    if ($null -eq $e) { continue }
    $result.last_transition = $stage
    $result.event_seq = $e.seq
    if ($stage -eq 'posted') {
        $result.subsystem = 'keyboard_queue'; $result.missing_evidence = 'matching_open_dispatch'
    } elseif ($stage -eq 'dispatched') {
        $result.subsystem = 'ui_delivery'; $result.missing_evidence = 'matching_open_ui_receive'
    } else {
        $ui = $e; $result.subsystem = 'switcher'; $result.missing_evidence = 'hooked_switcher_attempt'
    }
}
if ($null -ne $ui) {
    # This event has no chord ID. It is context from the same UI callback thread, not proof of a popup.
    $afterUi = @($near | Where-Object { $_.tid -eq $ui.tid -and $_.seq -gt $ui.seq -and $_.elapsed_us -ge $ui.elapsed_us } |
        Sort-Object -Property seq)
    $attempts = @(foreach ($e in $afterUi) {
        if ($e.event -ceq 'ui_received') { break }
        if ($e.event -ceq 'switcher_open' -and $e.d -eq 1) { $e }
    })
    if ($attempts.Count -eq 1) {
        $result.last_transition = 'switcher_open_attempt'
        $result.event_seq = $attempts[0].seq
        $result.missing_evidence = 'popup_creation_and_visibility'
    } elseif ($attempts.Count -gt 1) {
        $result.status = 'uncertain'; $result.matches_expected = $null
        $result.missing_evidence = 'unambiguous_switcher_open_attempt'
    }
}
Emit-Result
