[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:ProgramFiles "DangbeiRemoteSuite"),
    [string]$SourceDir = "",
    [switch]$NoDesktopShortcut,
    [switch]$NoLaunch
)

$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdmin)) {
    $argList = @(
        "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"",
        "-InstallDir", "`"$InstallDir`""
    )
    if (-not [string]::IsNullOrWhiteSpace($SourceDir)) {
        $argList += @("-SourceDir", "`"$SourceDir`"")
    }
    if ($NoDesktopShortcut) { $argList += "-NoDesktopShortcut" }
    if ($NoLaunch) { $argList += "-NoLaunch" }
    $proc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $argList -Wait -PassThru
    exit $proc.ExitCode
}

if ([string]::IsNullOrWhiteSpace($SourceDir)) {
    if (Test-Path (Join-Path $PSScriptRoot "dangbei-suite.exe")) {
        $SourceDir = $PSScriptRoot
    } else {
        $repoRoot = Split-Path $PSScriptRoot -Parent
        $relDir = Join-Path $repoRoot "target\release"
        if (Test-Path (Join-Path $relDir "dangbei-suite.exe")) {
            $SourceDir = $relDir
        } else {
            $SourceDir = $PSScriptRoot
        }
    }
}

$suiteSrc = Join-Path $SourceDir "dangbei-suite.exe"
$etwSrc = Join-Path $SourceDir "dangbei-etw.exe"
if (-not (Test-Path $suiteSrc)) { throw "Missing $suiteSrc" }
if (-not (Test-Path $etwSrc)) { throw "Missing $etwSrc" }

Write-Host "[dangbei-install] Stopping running processes..."
$prevEap = $ErrorActionPreference
$ErrorActionPreference = "Continue"
try {
    $existingTask = Get-ScheduledTask -TaskName "DangbeiRemoteSuiteETW" -ErrorAction SilentlyContinue
    if ($existingTask) {
        Stop-ScheduledTask -TaskName "DangbeiRemoteSuiteETW" -ErrorAction SilentlyContinue
    }
} catch {}
$ErrorActionPreference = $prevEap
Get-Process -Name "dangbei-suite", "dangbei-etw" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400

New-Item -ItemType Directory -Path $InstallDir -Force | Out-Null
Copy-Item -Path $suiteSrc -Destination (Join-Path $InstallDir "dangbei-suite.exe") -Force
Copy-Item -Path $etwSrc -Destination (Join-Path $InstallDir "dangbei-etw.exe") -Force

$regHelper = Join-Path $PSScriptRoot "register-etw-task.ps1"
if (Test-Path $regHelper) {
    Copy-Item -Path $regHelper -Destination (Join-Path $InstallDir "register-etw-task.ps1") -Force
}

$repoRoot = Split-Path $PSScriptRoot -Parent
$assetsSrc = Join-Path $SourceDir "assets"
if (-not (Test-Path $assetsSrc)) {
    $assetsSrc = Join-Path $repoRoot "assets"
}
$icoTarget = Join-Path $InstallDir "assets\app.ico"
if (Test-Path $assetsSrc) {
    $assetsDst = Join-Path $InstallDir "assets"
    New-Item -ItemType Directory -Path $assetsDst -Force | Out-Null
    Copy-Item -Path (Join-Path $assetsSrc "*") -Destination $assetsDst -Recurse -Force
}

$installedSuite = Join-Path $InstallDir "dangbei-suite.exe"
$installedEtw = Join-Path $InstallDir "dangbei-etw.exe"

& powershell.exe -NoProfile -ExecutionPolicy Bypass -File $regHelper -EtwExePath $installedEtw

$ws = New-Object -ComObject WScript.Shell
$iconLoc = if (Test-Path $icoTarget) { $icoTarget } else { "$installedSuite,0" }

$startMenuDir = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs"
$smLnkPath = Join-Path $startMenuDir "Dangbei Remote Suite.lnk"
if (Test-Path $startMenuDir) {
    $smLnk = $ws.CreateShortcut($smLnkPath)
    $smLnk.TargetPath = $installedSuite
    $smLnk.Arguments = "--ui"
    $smLnk.WorkingDirectory = $InstallDir
    $smLnk.IconLocation = $iconLoc
    $smLnk.Save()
}

if (-not $NoDesktopShortcut) {
    $desktopDir = [Environment]::GetFolderPath("DesktopDirectory")
    if (-not [string]::IsNullOrWhiteSpace($desktopDir)) {
        $dkLnk = $ws.CreateShortcut((Join-Path $desktopDir "Dangbei Remote Suite.lnk"))
        $dkLnk.TargetPath = $installedSuite
        $dkLnk.Arguments = "--ui"
        $dkLnk.WorkingDirectory = $InstallDir
        $dkLnk.IconLocation = $iconLoc
        $dkLnk.Save()
    }
}

if (-not $NoLaunch) {
    Write-Host "[dangbei-install] Launching dangbei-suite.exe unprivileged via Explorer shell..."
    Start-Process -FilePath "explorer.exe" -ArgumentList "`"$installedSuite`""
    Start-Sleep -Milliseconds 700
    if (Test-Path $smLnkPath) {
        Start-Process -FilePath "explorer.exe" -ArgumentList "`"$smLnkPath`""
    }
}

Write-Host "[dangbei-install] Installed cleanly to $InstallDir" -ForegroundColor Green
