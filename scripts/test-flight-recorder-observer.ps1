# Exercise Collect after an app crash without starting the Windows observer or reading real logs.
$ErrorActionPreference = 'Stop'
$recorder = Join-Path $PSScriptRoot 'flight-recorder.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('rf-observer-test-' + [Guid]::NewGuid().ToString('N'))
$diag = Join-Path $root 'diagnostics'

function Read-Collection([string]$Name, [switch]$Rolling) {
    $out = Join-Path $root ($Name + '.zip')
    $archive = & $recorder Collect -ConfigDir $root -IncludeObserver -IncludeRolling:$Rolling -OutputPath $out
    $dest = Join-Path $root $Name
    Expand-Archive -LiteralPath $archive -DestinationPath $dest
    $manifest = Get-Content -LiteralPath (Join-Path $dest 'manifest.json') -Raw | ConvertFrom-Json
    if (!$manifest.includes_observer -or !(Test-Path -LiteralPath (Join-Path $dest 'observer-synthetic.jsonl'))) {
        throw 'Lost the independent observer session.'
    }
    $actual = @(Get-ChildItem -LiteralPath $dest -File -Filter 'rolling-*.json').Count -gt 0
    if ($manifest.includes_rolling -ne $actual -or $manifest.requested_rolling -ne [bool]$Rolling) {
        throw "Checkpoint presence or request mismatch in $Name."
    }
    return $manifest
}

try {
    [void][IO.Directory]::CreateDirectory($diag)
    '{"window_events":[]}' | Set-Content -LiteralPath (Join-Path $diag 'observer-synthetic.jsonl') -Encoding UTF8
    $onlyObserver = Read-Collection 'no-checkpoint' -Rolling
    if (@($onlyObserver.reports).Count -or @($onlyObserver.incident_pairs).Count) {
        throw 'An observer session is not an app report.'
    }

    $checkpoint = 'rolling-123-1700000000000000.json'
    '{' | Set-Content -LiteralPath (Join-Path $diag $checkpoint) -Encoding UTF8
    $unreadable = Read-Collection 'unreadable-checkpoint' -Rolling
    if (!$unreadable.includes_rolling -or $checkpoint -notin $unreadable.parse_failures) {
        throw 'An included but unreadable checkpoint must be listed as a parse failure.'
    }
    $null = & $recorder Mark -Token 'alt' -ConfigDir $root
    $notRequested = Read-Collection 'not-requested'
    if ($notRequested.includes_rolling) { throw 'Unexpected checkpoint without -IncludeRolling.' }
    Write-Output 'PASS: observer archives distinguish requested, missing and unreadable checkpoints.'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
