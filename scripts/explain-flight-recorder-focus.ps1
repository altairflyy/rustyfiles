# Local analysis of a foreground transition. It does not infer its cause.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Token,
    [string]$ObserverPath,
    [string]$ConfigDir = $(if ($env:RUSTYFILES_CONFIG_DIR) { $env:RUSTYFILES_CONFIG_DIR } else { Join-Path $env:APPDATA 'rustyfiles' })
)
$ErrorActionPreference = 'Stop'
if ($Token -cnotmatch '\A[A-Za-z0-9_-]{1,64}\z') { throw 'Invalid incident token.' }

function Is-Counter($Value) {
    return ($Value -is [int] -or $Value -is [long]) -and $Value -ge 0
}


# An older source sample is evidence only when the recorder retained every sequence from that
# sample through this marker, including unrelated event kinds. Recorder::snapshot sorts by seq.
function Has-RetainedInterval($Report, $Source, $Destination, $Marker) {
    if ($Report.coverage -notcontains 'foreground_sampling' -or
        !(Is-Counter $Report.next_seq) -or $Report.next_seq -le $Marker.seq -or
        !(Is-Counter $Report.oldest_elapsed_us) -or $Report.oldest_elapsed_us -gt $Source.elapsed_us -or
        $Source.seq -ge $Destination.seq -or $Destination.seq -ge $Marker.seq -or
        $Source.elapsed_us -gt $Destination.elapsed_us -or $Marker.seq - $Source.seq -ge $Report.events.Count) { return $false }
    $expected = $Source.seq
    foreach ($entry in $Report.events) {
        if (!(Is-Counter $entry.seq)) { return $false }
        if ($entry.seq -lt $Source.seq -or $entry.seq -gt $Marker.seq) { continue }
        if ($entry.seq -ne $expected -or $entry.event -isnot [string] -or !$entry.event) { return $false }
        # A foreground change with inconsistent timing may have been discarded from the candidate pair.
        if ($entry.event -ceq 'foreground_sample' -and
            (!(Is-Counter $entry.elapsed_us) -or $entry.elapsed_us -lt $Source.elapsed_us -or $entry.elapsed_us -gt $Marker.elapsed_us)) { return $false }
        $expected++
    }
    return $expected -gt $Marker.seq
}

$out=[ordered]@{status='non_observable'; transition='unobserved'; observer='not_supplied'; cause='unobserved'; missing_evidence='manual_before_snapshot'}
function Emit-Result { $out | ConvertTo-Json -Compress }
$diag = Join-Path ([IO.Path]::GetFullPath($ConfigDir)) 'diagnostics'
if (!(Test-Path -LiteralPath $diag -PathType Container)) { Emit-Result; return }
$name = [regex]::new('\Aincident-' + [regex]::Escape($Token) + '-(?<pid>[0-9]+)-(?<start>[0-9]+)-before\.json\z')
$files = @(Get-ChildItem -LiteralPath $diag -File -Filter ('incident-' + $Token + '-*-before.json') |
    Where-Object { $name.IsMatch($_.Name) } | Select-Object -First 9)
if ($files.Count -eq 0) { Emit-Result; return }
if ($files.Count -gt 8) {
    $out.status = 'uncertain'; $out.missing_evidence = 'one_isolated_incident'
    Emit-Result; return
}


$hits=@()
$needContinuity=$false
$incomplete=$false
foreach($file in $files) {
    $id=$name.Match($file.Name)
    try {
        if ($file.Length -gt 32MB -or ($file.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
            throw 'Not a bounded local snapshot.'
        }
        $json = Get-Content -LiteralPath $file.FullName -Raw -Encoding UTF8
        if ($json -cnotmatch '\A[\x20\t\r\n]*\{') { throw 'Expected a JSON object.' }
        $r = $json | ConvertFrom-Json
        if ($r -isnot [pscustomobject] -or !(Is-Counter $r.schema) -or $r.schema -ne 2 -or
            $r.phase -isnot [string] -or $r.phase -cnotmatch '\Abefore\z' -or
            !(Is-Counter $r.pid) -or $r.pid -eq 0 -or $r.pid -gt [uint32]::MaxValue -or
            [string]$r.pid -cne $id.Groups['pid'].Value -or !(Is-Counter $r.process_start_unix_us) -or
            $r.process_start_unix_us -eq 0 -or [string]$r.process_start_unix_us -cne $id.Groups['start'].Value -or
            !(Is-Counter $r.captured_elapsed_us) -or $r.events -isnot [array] -or $r.events.Count -gt 65536) {
            throw 'Snapshot type, identity or capture time is missing or inconsistent.'
        }
        if (!(Is-Counter $r.dropped_total) -or !(Is-Counter $r.overwritten_total) -or !(Is-Counter $r.busy_slots) -or
            $r.dropped_total -gt 0 -or $r.overwritten_total -gt 0 -or $r.busy_slots -gt 0) { $incomplete = $true }

        $events=@(foreach($e in $r.events) {
            if ($e.event -isnot [string] -or $e.event -cnotmatch '\A(incident|foreground_sample)\z') { continue }
            if (!(Is-Counter $e.elapsed_us) -or !(Is-Counter $e.seq) -or !(Is-Counter $e.a) -or !(Is-Counter $e.b)) {
                $incomplete=$true; continue
            }
            if ($e.elapsed_us -le $r.captured_elapsed_us) { $e }
        })
        $marker=$events | Where-Object {$_.event -ceq 'incident' -and $_.a -eq 0 -and $_.b -eq 0} |
            Sort-Object -Property seq | Select-Object -Last 1
        if (!$marker) { $incomplete=$true; continue }
        $pair=@($events | Where-Object {$_.event -ceq 'foreground_sample' -and $_.seq -lt $marker.seq -and
            $_.elapsed_us -le $marker.elapsed_us} | Sort-Object -Property seq | Select-Object -Last 2)
        $floor=$marker.elapsed_us-5000000L
        if ($pair.Count -eq 2 -and $pair[1].elapsed_us -ge $floor -and
            $pair[0].a -gt 0 -and $pair[1].a -gt 0 -and $pair[0].b -eq $r.pid -and
            $pair[1].b -gt 0 -and $pair[1].b -ne $r.pid) {
            if ($pair[0].elapsed_us -lt $floor) {
                # Events are emitted on changes, not periodically. Never bridge two recorder starts.
                $samePid=@($files | Where-Object {$name.Match($_.Name).Groups['pid'].Value -ceq $id.Groups['pid'].Value})
                if ($samePid.Count -ne 1 -or $incomplete -or !(Has-RetainedInterval $r $pair[0] $pair[1] $marker)) {
                    $needContinuity=$true
                    continue
                }
            }
            $hits += [pscustomobject]@{pid=$pair[1].b; hwnd=$pair[1].a; unix_ms=([decimal]$r.process_start_unix_us+$pair[1].elapsed_us)/1000}
        }
    } catch { $incomplete=$true }
}
$out.missing_evidence=if ($needContinuity) {'retained_same_process_sequence'} else {'own_to_external_sample_pair'}
if ($incomplete -or $hits.Count -gt 1 -or ($needContinuity -and $hits.Count -gt 0)) {
    $out.status='uncertain'; $out.missing_evidence='complete_unambiguous_marker_trace'
} elseif ($hits.Count -eq 1) {
    $out.status='observed'; $out.transition='own_to_external'; $out.missing_evidence='activation_initiator'
    if ($ObserverPath) {
        $out.observer='not_corroborated'
        try {
            $item=Get-Item -LiteralPath $ObserverPath
            if ($item.PSIsContainer -or $item.Length -gt 10MB -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint)) {
                throw 'Expected a bounded observer file.'
            }
            $hit=$hits[0]; $matched=$false
            foreach($line in Get-Content -LiteralPath $item.FullName -Encoding UTF8) {
                $sample=$line | ConvertFrom-Json
                foreach($e in $sample.window_events) {
                    if ($e.code -ne 3 -or $e.pid -ne $hit.pid -or $e.hwnd -ne $hit.hwnd) { continue }
                    $utc=[datetimeoffset]$e.utc
                    if ([math]::Abs($utc.ToUnixTimeMilliseconds()-$hit.unix_ms) -lt 500) { $matched=$true }
                }
            }
            if ($matched) { $out.observer='destination_corroborated' }
        } catch { $out.observer='unavailable' }
    }
}
Emit-Result
