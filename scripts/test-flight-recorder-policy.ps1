# Synthetic marker tests; does not start RustyFiles, the Dock, or an observer.
[CmdletBinding()]
param()
$ErrorActionPreference='Stop'
$script=Join-Path $PSScriptRoot 'flight-recorder.ps1'
$dir=Join-Path ([IO.Path]::GetTempPath()) ('rf-recorder-policy-' + [guid]::NewGuid().ToString('N'))
$previous=$env:RUSTYFILES_FLIGHT_RECORDER
$flag=Join-Path $dir 'flight-recorder.enabled'
$disabled=Join-Path $dir 'flight-recorder.disabled'
try {
    $env:RUSTYFILES_FLIGHT_RECORDER=$null
    $a=& $script Enable -ConfigDir $dir
    if (!(Test-Path $flag) -or $a -notmatch 'Legacy opt-in') { throw 'Legacy enable failed' }
    $a=& $script Disable -ConfigDir $dir
    if ((Test-Path $flag) -or (Test-Path $disabled) -or $a -notmatch 'does NOT disable QA') { throw 'Legacy disable wrongly claims QA off' }
    $a=& $script Disable -Qa -ConfigDir $dir
    if (!(Test-Path $disabled) -or $a -notmatch 'QA opt-out set') { throw 'QA disable failed' }
    $a=& $script Enable -ConfigDir $dir
    if (!(Test-Path $disabled) -or $a -notmatch 'wins on QA builds') { throw 'Legacy enable bypasses QA disable' }
    $env:RUSTYFILES_FLIGHT_RECORDER='0'
    $a=& $script Enable -Qa -ConfigDir $dir
    if ((Test-Path $disabled) -or !(Test-Path $flag) -or $a -notmatch 'still keeps recording off') { throw 'env=0 ignored' }
    $env:RUSTYFILES_FLIGHT_RECORDER=$null
    $null=& $script Disable -ConfigDir $dir
    $a=& $script Enable -Qa -ConfigDir $dir
    if ((Test-Path $disabled) -or (Test-Path $flag) -or $a -notmatch 'Local settings recording') { throw 'QA enable did not restore default Settings' }
    $accepted=$false
    try {
        $null=& $script Mark -Qa -ConfigDir $dir
        $accepted=$true
    } catch { if ("$_" -notmatch 'Settings mode uses rolling') { throw } }
    if ($accepted -or (Test-Path (Join-Path $dir 'diagnostics/capture.request'))) { throw 'Settings mode accepted unsupported marker' }
    'PASS CLI flags, legacy precedence, QA env override, and refusal of unsupported marker'
} finally {
    $env:RUSTYFILES_FLIGHT_RECORDER=$previous
    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
}
