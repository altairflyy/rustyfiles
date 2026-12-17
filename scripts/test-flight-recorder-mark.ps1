# Repeated Mark calls must replace capture.request, even when the new token is shorter.
$ErrorActionPreference = 'Stop'
$recorder = Join-Path $PSScriptRoot 'flight-recorder.ps1'
$root = Join-Path ([IO.Path]::GetTempPath()) ('rf-mark-test-' + [Guid]::NewGuid().ToString('N'))
$diag = Join-Path $root 'diagnostics'
$request = Join-Path $diag 'capture.request'

try {
    foreach ($token in @('alt-glass', 'alt')) {
        $printed = & $recorder Mark -ConfigDir $root -Token $token
        if ($printed -cne $token -or [IO.File]::ReadAllText($request) -cne $token) {
            throw 'The latest explicit token did not replace the previous marker.'
        }
    }
    $generated = & $recorder Mark -ConfigDir $root
    if ($generated -cnotmatch '\A[0-9a-f]{32}\z' -or [IO.File]::ReadAllText($request) -cne $generated) {
        throw 'The generated token did not replace the previous marker.'
    }
    # The marker is ASCII. Invalid input must not replace the last usable request.
    $valid = 'AZaz09_-' + ('x' * 56)
    $null = & $recorder Mark -ConfigDir $root -Token $valid
    foreach ($invalid in @(('alt' + [char]10), ('alt' + [char]0x212A), ($valid + 'x'))) {
        $rejected = $false
        try { $null = & $recorder Mark -ConfigDir $root -Token $invalid }
        catch {
            if ($_.Exception.Message -ne 'Invalid incident token.') { throw }
            $rejected = $true
        }
        if (!$rejected -or [IO.File]::ReadAllText($request) -cne $valid) {
            throw 'Invalid token accepted or valid 64-character marker changed.'
        }
    }
    $files = @(Get-ChildItem -LiteralPath $diag -File -Force -Name)
    if ($files.Count -ne 1 -or $files[0] -cne 'capture.request') {
        throw 'Mark left temporary or backup files in diagnostics.'
    }
    Write-Output 'PASS: Mark replaces only valid requests without leaving a backup.'
} finally {
    if (Test-Path -LiteralPath $root) { Remove-Item -LiteralPath $root -Recurse -Force }
}
