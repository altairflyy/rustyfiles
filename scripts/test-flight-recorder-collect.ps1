# Run in Windows PowerShell 5.1 or PowerShell 7. Uses only synthetic reports in a temporary directory.
$ErrorActionPreference = 'Stop'
$recorder = Join-Path $PSScriptRoot 'flight-recorder.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('rf-collect-test-' + [Guid]::NewGuid().ToString('N'))
$diag = Join-Path $root 'diagnostics'

function Write-Report([string]$Name, [string]$Phase, [int]$ProcessId = 123, [long]$StartUs = 1700000000000000) {
    $report = [ordered]@{
        schema = 2; pid = $ProcessId; process_start_unix_us = $StartUs
        phase = $Phase; events = @(); observed = @{}
    }
    $report | ConvertTo-Json | Set-Content -LiteralPath (Join-Path $diag $Name) -Encoding UTF8
}

try {
    $token = & $recorder Mark -Token 'alt' -ConfigDir $root
    if ($token -cne 'alt') { throw 'Mark did not return the token.' }
    $before = 'incident-alt-123-1700000000000000-before.json'
    $other = 'incident-alt-glass-123-1700000000000000-after.json'
    Write-Report $before 'before'
    Write-Report $other 'after'
    Write-Report 'incident-alt-glass-123-1700000000000000-before.json' 'before'
    Write-Report 'rolling-123-1700000000000000.json' 'rolling'
    Write-Report 'incident-alt-77-123-1700000000000000-after.json' 'after'
    Write-Report 'incident-alt-123-1700000000000000-backup.json' 'before'
    Write-Report 'incident-ALT-456-1700000000000001-after.json' 'after'

    # An omitted token reads the marker. A similarly named incident must not supply the missing half.
    $archive = & $recorder Collect -ConfigDir $root
    $dest = Join-Path $root 'unpacked'
    Expand-Archive -LiteralPath $archive -DestinationPath $dest
    $entries = @(Get-ChildItem -LiteralPath $dest -File -Name)
    if ($entries.Count -ne 2 -or $before -cnotin $entries -or 'manifest.json' -cnotin $entries) {
        throw "Unexpected archive entries: $($entries -join ', ')"
    }
    $manifest = Get-Content -LiteralPath (Join-Path $dest 'manifest.json') -Raw | ConvertFrom-Json
    $pairs = @($manifest.incident_pairs)
    if ($pairs.Count -ne 1 -or !$pairs[0].before -or $pairs[0].after) {
        throw 'Manifest incorrectly reported a complete incident.'
    }

    # Explicit, hyphenated tokens still work independently.
    $second = & $recorder Collect -ConfigDir $root -Token 'alt-glass' -IncludeRolling
    $secondDest = Join-Path $root 'unpacked-other'
    Expand-Archive -LiteralPath $second -DestinationPath $secondDest
    $selected = @(Get-ChildItem -LiteralPath $secondDest -File -Name)
    if ($selected.Count -ne 4 -or $other -cnotin $selected -or 'rolling-123-1700000000000000.json' -cnotin $selected) {
        throw 'Expected only the hyphenated incident, requested checkpoint and manifest.'
    }
    $complete = Get-Content -LiteralPath (Join-Path $secondDest 'manifest.json') -Raw | ConvertFrom-Json
    if (@($complete.incident_pairs).Count -ne 1 -or !$complete.incident_pairs[0].before -or !$complete.incident_pairs[0].after) {
        throw 'Lost a complete before/after pair.'
    }
    # One token can span several process lifetimes. Do not invent a pair across
    # a PID reuse, or fold a different PID with the same start time into it.
    Write-Report 'incident-multi-123-1700000000000000-before.json' 'before'
    Write-Report 'incident-multi-123-1700000000000001-after.json' 'after' 123 1700000000000001
    Write-Report 'incident-multi-456-1700000000000001-before.json' 'before' 456 1700000000000001
    Write-Report 'incident-multi-456-1700000000000001-after.json' 'after' 456 1700000000000001
    $multi = & $recorder Collect -ConfigDir $root -Token 'multi'
    $multiDest = Join-Path $root 'unpacked-multi'
    Expand-Archive -LiteralPath $multi -DestinationPath $multiDest
    $mixed = Get-Content -LiteralPath (Join-Path $multiDest 'manifest.json') -Raw | ConvertFrom-Json
    $pairs = @($mixed.incident_pairs)
    $first = @($pairs | Where-Object { $_.pid -eq 123 -and $_.process_start_unix_us -eq 1700000000000000 })
    $reuse = @($pairs | Where-Object { $_.pid -eq 123 -and $_.process_start_unix_us -eq 1700000000000001 })
    $otherPid = @($pairs | Where-Object { $_.pid -eq 456 -and $_.process_start_unix_us -eq 1700000000000001 })
    if (@($mixed.reports).Count -ne 4 -or $pairs.Count -ne 3 -or
        $first.Count -ne 1 -or !$first[0].before -or $first[0].after -or
        $reuse.Count -ne 1 -or $reuse[0].before -or !$reuse[0].after -or
        $otherPid.Count -ne 1 -or !$otherPid[0].before -or !$otherPid[0].after) {
        throw 'Manifest mixed different process IDs or start times under one token.'
    }
    Write-Output 'PASS: Collect isolates incident files and process-specific before/after pairs.'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
