# Tests cash's filled winget manifests (packaging\winget\out, from scripts/winget-pr.py)
# in Windows Sandbox with winget-pkgs' Tools/SandboxTest.ps1, unattended, then closes
# the Sandbox window it opened (docs/RELEASING.md, step 8).
#
#   pwsh -File scripts\winget-sandbox.ps1 -SandboxTest PATH\SandboxTest.ps1 -Out DIRECTORY
#
# Fetch SandboxTest.ps1 afresh each release and read what it runs on the host first. It
# must run outside any app container: Claude's desktop app starts this with
# Win32_Process Create. Everything it prints goes to DIRECTORY\sandbox-run.log, its exit
# code to DIRECTORY\sandbox-run.exit once it is done.
param(
    [Parameter(Mandatory)] [string] $SandboxTest,
    [Parameter(Mandatory)] [string] $Out,
    [string] $Manifest = (Join-Path (Split-Path -Parent $PSScriptRoot) 'packaging\winget\out')
)

New-Item -ItemType Directory -Force -Path $Out | Out-Null
$log = Join-Path $Out 'sandbox-run.log'
$map = Join-Path $Out 'sandbox-map'
New-Item -ItemType Directory -Force -Path $map | Out-Null

# Run inside the Sandbox, by Windows PowerShell 5.1, which breaks an argument at an inner
# double quote: no `cash -c` here.
$check = {
    $env:CASH_NO_OFFER = '1'
    Write-Host '--> cash on PATH'
    (Get-Command cash -ErrorAction SilentlyContinue).Source
    Write-Host '--> cash --version'
    cash --version
    Write-Host '--> a help page from the installed cash'
    cash help agents | Select-Object -First 3
    Write-Host '--> winget list'
    winget list --id tomcoolpxl.cash --accept-source-agreements --disable-interactivity
    Write-Host '--> winget uninstall'
    winget uninstall --id tomcoolpxl.cash --silent --accept-source-agreements --disable-interactivity
    Write-Host "uninstall exit $LASTEXITCODE"
    Write-Host '--> what is left in the uninstall key'
    Get-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\*' -ErrorAction SilentlyContinue |
        Where-Object { $_.PSChildName -like '*B7E3A0C4*' } | Select-Object PSChildName, DisplayName, DisplayVersion
}

$start = Get-Date
try {
    & $SandboxTest -Manifest $Manifest -MapFolder $map -Unattended 40 -Script $check *> $log
    $status = $LASTEXITCODE
} finally {
    # SandboxTest.ps1 leaves its window open when it is done. Close the one this run
    # opened, as SandboxTest.ps1 closes an old one before it starts (the same two
    # processes); a Sandbox started before this run is left alone.
    Get-Process -Name 'WindowsSandboxRemoteSession', 'WindowsSandboxClient' -ErrorAction SilentlyContinue |
        Where-Object { $_.StartTime -ge $start } |
        Stop-Process -ErrorAction SilentlyContinue
}
$status | Set-Content -Path (Join-Path $Out 'sandbox-run.exit')
