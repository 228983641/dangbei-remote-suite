[CmdletBinding()]
param(
    [string]$InstallDir = (Join-Path $env:ProgramFiles "DangbeiRemoteSuite"),
    [switch]$ResetEtwLog,
    [switch]$RemoveUserData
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
    if ($ResetEtwLog) { $argList += "-ResetEtwLog" }
    if ($RemoveUserData) { $argList += "-RemoveUserData" }
    $proc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $argList -Wait -PassThru
    exit $proc.ExitCode
}

Write-Host "[dangbei-uninstall] Stopping executables and scheduled tasks..."
foreach ($tn in @("DangbeiRemoteSuiteETW", "DangbeiRemoteSuiteAutoStart")) {
    & schtasks.exe /End /TN $tn 2>$null | Out-Null
    & schtasks.exe /Delete /F /TN $tn 2>$null | Out-Null
}

Get-Process -Name "dangbei-suite", "dangbei-etw" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 400

# Remove HKCU Run entry if present
$runKey = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Run"
if (Test-Path $runKey) {
    Remove-ItemProperty -Path $runKey -Name "DangbeiRemoteSuite" -ErrorAction SilentlyContinue
}

# Restore AppKey\7 browser home behavior
$appKey7 = "HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\AppKey\7"
if (Test-Path $appKey7) {
    Remove-Item -Path $appKey7 -Recurse -Force -ErrorAction SilentlyContinue
}

if ($ResetEtwLog) {
    $bthKey = "HKLM:\SYSTEM\CurrentControlSet\Services\BthPort\Parameters"
    if (Test-Path $bthKey) {
        Remove-ItemProperty -Path $bthKey -Name "EtwLogSensitiveData" -ErrorAction SilentlyContinue
        Write-Host "[dangbei-uninstall] Removed EtwLogSensitiveData registry value."
    }
}

$shortcuts = @(
    (Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\Dangbei Remote Suite.lnk"),
    (Join-Path ([Environment]::GetFolderPath("DesktopDirectory")) "Dangbei Remote Suite.lnk"),
    (Join-Path $env:PUBLIC "Desktop\Dangbei Remote Suite.lnk")
)
foreach ($sc in $shortcuts) {
    if (Test-Path $sc) {
        Remove-Item -Path $sc -Force -ErrorAction SilentlyContinue
    }
}

if (Test-Path $InstallDir) {
    Set-Location $env:TEMP
    Remove-Item -Path $InstallDir -Recurse -Force
    Write-Host "[dangbei-uninstall] Removed $InstallDir" -ForegroundColor Green
}

if ($RemoveUserData) {
    $userData = Join-Path $env:LOCALAPPDATA "DangbeiRemoteSuite"
    if (Test-Path $userData) {
        Remove-Item -Path $userData -Recurse -Force
        Write-Host "[dangbei-uninstall] Removed user data $userData"
    }
}

Write-Host "[dangbei-uninstall] Uninstall complete." -ForegroundColor Green
