# Synthetic snapshots only. Run with a normal PowerShell session on any OS.
$ErrorActionPreference = 'Stop'
$explain = Join-Path $PSScriptRoot 'explain-flight-recorder-alt-tab.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('rf-alt-tab-' + [Guid]::NewGuid().ToString('N'))
$diag = Join-Path $root 'diagnostics'
$null = [IO.Directory]::CreateDirectory($diag)

function Event($Name, $Seq, $At, $A=0, $B=0, $C=0, $D=0, $Tid=11) {
    @{event=$Name; seq=$Seq; elapsed_us=$At; a=$A; b=$B; c=$C; d=$D; tid=$Tid}
}
function Save-Snapshot([string]$Label, [object[]]$Events, [long]$PidValue=210, [long]$Start=1000,
                       [int]$Dropped=0, [long]$FilenameStart=$Start, [string]$Phase='before') {
    $file = Join-Path $diag "incident-$Label-$PidValue-$FilenameStart-before.json"
    $r = @{schema=2; phase=$Phase; pid=$PidValue; process_start_unix_us=$Start; captured_elapsed_us=10000000;
           dropped_total=$Dropped; overwritten_total=0; busy_slots=0; events=$Events}
    [IO.File]::WriteAllText($file, ($r | ConvertTo-Json -Depth 4 -Compress))
}
function Assert-Result($Label, $Status, $Route, $Stage, $Evidence, [string]$ExpectedRoute='RustyFiles') {
    $r = & $explain -Token $Label -ConfigDir $root -ExpectedRoute $ExpectedRoute | ConvertFrom-Json
    if ($r.status -cne $Status -or $r.hook_route -cne $Route -or $r.last_transition -cne $Stage -or
        $r.missing_evidence -cne $Evidence -or $r.expected_route -cne $ExpectedRoute) {
        throw "$Label returned an unexpected diagnosis: $($r | ConvertTo-Json -Compress)"
    }
    return $r
}

try {
    $pass = Event hook_decision 10 9000000 9 19 0
    Save-Snapshot pass @($pass)
    # A nearby token with its own complete report cannot contaminate the selected incident.
    Save-Snapshot pass-other @($pass)
    Save-Snapshot PASS @($pass) 211
    $r = Assert-Result pass observed Windows hook_decision native_picker_visibility
    if ($r.matches_expected -ne $false -or $r.hook_flags -notcontains 'stand_down') {
        throw 'Pass flags or route mismatch were lost.'
    }
    $r = Assert-Result pass observed Windows hook_decision native_picker_visibility Windows
    if ($r.matches_expected -ne $true) { throw 'Matching Windows route was not reported.' }

    $code = (37 -shl 16) -bor 32
    $hook = Event hook_decision 12 9020000 9 775 37
    $post = Event posted 11 9019000 $code
    $dispatch = Event dispatched 13 9021000 $code
    $ui = Event ui_received 14 9022000 $code 0 0 0 21
    $attempt = Event switcher_open 15 9023000 100 2 0 1 21
    Save-Snapshot queued @($post,$hook,$dispatch)
    $null = Assert-Result queued observed RustyFiles dispatched matching_open_ui_receive
    Save-Snapshot full @($post,$hook,$dispatch,$ui,$attempt)
    $r = Assert-Result full observed RustyFiles switcher_open_attempt popup_creation_and_visibility
    if ($r.matches_expected -ne $true -or $r.event_seq -ne 15 -or $r.subsystem -cne 'switcher') {
        throw 'Full chain lost its confirmed endpoint.'
    }
    Save-Snapshot no-selection @($post,$hook,$dispatch,$ui,
        (Event switcher_open 15 9023000 100 0 ([uint64]::MaxValue) 1 21))
    $null = Assert-Result no-selection observed RustyFiles switcher_open_attempt popup_creation_and_visibility
    Save-Snapshot ui-only @($hook,$ui,(Event switcher_open 15 9023000 100 2 0 1 22))
    $null = Assert-Result ui-only observed RustyFiles ui_received hooked_switcher_attempt
    Save-Snapshot unhooked @($hook,$ui,(Event switcher_open 15 9023000 100 2 0 0 21))
    $null = Assert-Result unhooked observed RustyFiles ui_received hooked_switcher_attempt
    Save-Snapshot intervening @($hook,$ui,(Event ui_received 15 9022500 1 0 0 0 21),
        (Event switcher_open 16 9023000 100 2 0 1 21))
    $null = Assert-Result intervening observed RustyFiles ui_received hooked_switcher_attempt

    Save-Snapshot double-attempt @($hook,$ui,$attempt,(Event switcher_open 16 9024000 100 2 0 1 21))
    $null = Assert-Result double-attempt uncertain RustyFiles ui_received unambiguous_switcher_open_attempt

    # Same PID reused, old/colliding chord IDs, a different chord, and a non-Open effect are not evidence.
    Save-Snapshot reuse @($hook) 210 1000
    Save-Snapshot reuse @($post,$dispatch,$ui,$attempt) 210 1001
    $null = Assert-Result reuse observed RustyFiles hook_decision matching_open_post
    Save-Snapshot outside @($hook,(Event ui_received 3 4500000 $code),(Event dispatched 4 7500000 $code),
        (Event posted 13 9020100 ((38 -shl 16) -bor 32)),(Event posted 14 9020200 ((37 -shl 16) -bor 36)))
    $null = Assert-Result outside observed RustyFiles hook_decision matching_open_post
    Save-Snapshot reinstall @($hook,$post,$dispatch,$ui,(Event reinstall 16 9024000))
    $null = Assert-Result reinstall uncertain RustyFiles hook_decision unambiguous_keyboard_hook_epoch
    Save-Snapshot collision @($hook,$post,(Event posted 13 9020100 $code))
    $null = Assert-Result collision uncertain RustyFiles hook_decision unambiguous_open_stages
    Save-Snapshot collision-code @($hook,$post,(Event ui_received 14 9022000 ($code + 1)))
    $null = Assert-Result collision-code uncertain RustyFiles hook_decision unambiguous_open_stages

    $null = Assert-Result absent non_observable $null $null manual_before_snapshot
    Save-Snapshot empty @()
    $null = Assert-Result empty non_observable $null $null retained_physical_alt_tab_hook_decision
    Save-Snapshot quiet @((Event hook_decision 2 3000000 9 3),
        (Event hook_decision 3 8000000 9 4099),(Event hook_decision 4 8500000 9 2051),
        (Event hook_decision 5 9200000 9 1799 37))
    $null = Assert-Result quiet non_observable $null $null retained_physical_alt_tab_hook_decision
    Save-Snapshot multiple @($pass,$hook)
    $null = Assert-Result multiple uncertain $null $null single_recent_physical_alt_tab
    Save-Snapshot parallel @($pass) 210 1000
    Save-Snapshot parallel @($hook) 220 1001
    $null = Assert-Result parallel uncertain $null $null single_recent_physical_alt_tab
    Save-Snapshot loss @($hook) 210 1000 1
    $r = Assert-Result loss uncertain RustyFiles hook_decision complete_recent_hook_history
    if ($null -ne $r.matches_expected) { throw 'Incomplete evidence was reported as definitive.' }
    Save-Snapshot ongoing @((Event hook_decision 10 9000000 9 903 37))
    $null = Assert-Result ongoing uncertain RustyFiles hook_decision new_switcher_chord_open
    Save-Snapshot other-process-loss @($hook) 210 1000
    Save-Snapshot other-process-loss @() 211 1001 1
    $null = Assert-Result other-process-loss uncertain RustyFiles hook_decision complete_recent_hook_history
    Save-Snapshot identity @($hook) 210 1000 0 1001
    $null = Assert-Result identity uncertain $null $null readable_matching_snapshot
    Save-Snapshot non-process-pid @($hook) 4294967296
    $null = Assert-Result non-process-pid uncertain $null $null readable_matching_snapshot
    Save-Snapshot array-root @($hook)
    $arrayPath = Join-Path $diag 'incident-array-root-210-1000-before.json'
    [IO.File]::WriteAllText($arrayPath, ('[' + [IO.File]::ReadAllText($arrayPath) + ']'))
    $null = Assert-Result array-root uncertain $null $null readable_matching_snapshot
    Save-Snapshot wrong-phase @($hook) 210 1000 0 1000 'after'
    $null = Assert-Result wrong-phase uncertain $null $null readable_matching_snapshot

    Save-Snapshot malformed-phase @($hook) 210 1000 0 1000 ('be' + [char]0 + 'fore')
    $null = Assert-Result malformed-phase uncertain $null $null readable_matching_snapshot
    Save-Snapshot malformed-event @((Event ('hook' + [char]0 + '_decision') 10 9000000 9 3))
    $null = Assert-Result malformed-event non_observable $null $null retained_physical_alt_tab_hook_decision
    [IO.File]::WriteAllText((Join-Path $diag 'incident-corrupt-210-1000-before.json'), '{')
    $null = Assert-Result corrupt uncertain $null $null readable_matching_snapshot
    Save-Snapshot fragile @($pass) 210
    [IO.File]::WriteAllText((Join-Path $diag 'incident-fragile-220-1001-before.json'), '{')
    $null = Assert-Result fragile uncertain Windows hook_decision complete_recent_hook_history
    foreach ($i in 210..218) { Save-Snapshot crowded @($pass) $i }
    $null = Assert-Result crowded uncertain $null $null one_isolated_incident
    $rejected = $false
    try { $null = & $explain -Token ('pass' + [char]10) -ConfigDir $root -ExpectedRoute RustyFiles }
    catch {
        if ($_.Exception.Message -cne 'Invalid incident token.') { throw }
        $rejected = $true
    }
    if (!$rejected) { throw 'A non-ASCII-token suffix was accepted.' }

    Write-Output 'PASS: Alt+Tab diagnoses route, last evidence and scope without inferring picker visibility.'
} finally { [IO.Directory]::Delete($root, $true) }
