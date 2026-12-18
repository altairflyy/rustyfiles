# Exercise the schema 1 and 2 incident naming contract using temporary, synthetic reports.
$ErrorActionPreference = 'Stop'
$recorder = Join-Path $PSScriptRoot 'flight-recorder.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('rf-identity-test-' + [Guid]::NewGuid().ToString('N'))
$diag = Join-Path $root 'diagnostics'

try {
    [void][IO.Directory]::CreateDirectory($diag)
    $valid = [ordered]@{
        'incident-auto-17-41-100-before.json' = '{"schema":1,"pid":41,"process_start_unix_us":100,"phase":"before","events":[]}'
        'incident-auto-17-42-101-before.json' = '{"schema":2,"pid":42,"process_start_unix_us":101,"phase":"automatic","events":[]}'
        'incident-auto-17-42-101-after.json'  = '{"schema":2,"pid":42,"process_start_unix_us":101,"phase":"after","events":[]}'
    }
    $invalid = [ordered]@{
        'incident-auto-17-43-103-before.json' = '{}'
        'incident-auto-17-44-104-after.json'  = 'null'
        'incident-auto-17-45-100-after.json'  = '{"schema":2,"pid":41,"process_start_unix_us":100,"phase":"after","events":[]}'
        'incident-auto-17-41-105-after.json'  = '{"schema":2,"pid":41,"process_start_unix_us":100,"phase":"after","events":[]}'
        'incident-auto-17-41-100-after.json'  = '{"schema":2,"pid":41,"process_start_unix_us":100,"phase":"automatic","events":[]}'
        'incident-auto-17-46-106-before.json' = '{"schema":2,"pid":"46","process_start_unix_us":106,"phase":"before","events":[]}'
        'incident-auto-17-47-107-before.json' = '[{"schema":2,"pid":47,"process_start_unix_us":107,"phase":"before","events":[]}]'
        'incident-auto-17-48-108-before.json' = '{"schema":2,"pid":48,"process_start_unix_us":108.0,"phase":"before","events":[]}'
        'incident-auto-17-4294967296-109-before.json' = '{"schema":2,"pid":4294967296,"process_start_unix_us":109,"phase":"before","events":[]}'
        'incident-auto-17-49-110-before.json' = '{"schema":2,"pid":49,"process_start_unix_us":110,"phase":"be\u0000fore","events":[]}'
        'incident-auto-17-50-111-before.json' = '{"schema":2,"pid":50,"process_start_unix_us":111,"phase":"automatic\u00ad","events":[]}'
    }
    foreach ($entry in ($valid + $invalid).GetEnumerator()) {
        [IO.File]::WriteAllText((Join-Path $diag $entry.Key), $entry.Value)
    }
    $archive = & $recorder Collect -ConfigDir $root -Token 'auto-17'
    $dest = Join-Path $root 'out'
    Expand-Archive -LiteralPath $archive -DestinationPath $dest
    $manifest = Get-Content -LiteralPath (Join-Path $dest 'manifest.json') -Raw | ConvertFrom-Json
    $pairs = @($manifest.incident_pairs)
    $manual = @($pairs | Where-Object { $_.pid -eq 41 -and $_.process_start_unix_us -eq 100 })
    $auto = @($pairs | Where-Object { $_.pid -eq 42 -and $_.process_start_unix_us -eq 101 })
    if (@($manifest.reports).Count -ne 3 -or $pairs.Count -ne 2 -or
        $manual.Count -ne 1 -or !$manual[0].before -or $manual[0].after -or
        $auto.Count -ne 1 -or !$auto[0].before -or !$auto[0].after) {
        throw 'An invalid identity completed a pair, or a genuine manual or automatic snapshot was lost.'
    }
    if (@($manifest.identity_failures).Count -ne $invalid.Count -or @($manifest.parse_failures).Count) {
        throw 'Identity failures and JSON parse failures must be reported separately.'
    }
    foreach ($entry in $invalid.GetEnumerator()) {
        if ($entry.Key -cnotin $manifest.identity_failures -or
            [IO.File]::ReadAllText((Join-Path $dest $entry.Key)) -cne $entry.Value) {
            throw "An anomalous report was not flagged and preserved: $($entry.Key)"
        }
    }
    Write-Output 'PASS: incident identity must agree with the file name; invalid reports remain in the archive.'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
