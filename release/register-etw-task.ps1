[CmdletBinding()]
param(
    [string]$EtwExePath = ""
)

$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdmin)) {
    $argList = @("-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "`"$PSCommandPath`"")
    if (-not [string]::IsNullOrWhiteSpace($EtwExePath)) {
        $argList += @("-EtwExePath", "`"$EtwExePath`"")
    }
    $proc = Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $argList -Wait -PassThru
    exit $proc.ExitCode
}

if ([string]::IsNullOrWhiteSpace($EtwExePath)) {
    $candidates = @(
        (Join-Path $PSScriptRoot "dangbei-etw.exe"),
        (Join-Path $env:ProgramFiles "DangbeiRemoteSuite\dangbei-etw.exe"),
        (Join-Path (Split-Path $PSScriptRoot -Parent) "target\release\dangbei-etw.exe")
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) {
            $EtwExePath = (Resolve-Path $c).Path
            break
        }
    }
}

if ([string]::IsNullOrWhiteSpace($EtwExePath) -or -not (Test-Path $EtwExePath)) {
    throw "Cannot locate dangbei-etw.exe. Pass -EtwExePath <path>."
}

$bthKey = "HKLM:\SYSTEM\CurrentControlSet\Services\BthPort\Parameters"
if (-not (Test-Path $bthKey)) {
    New-Item -Path $bthKey -Force | Out-Null
}
$prev = (Get-ItemProperty -Path $bthKey -Name "EtwLogSensitiveData" -ErrorAction SilentlyContinue).EtwLogSensitiveData
New-ItemProperty -Path $bthKey -Name "EtwLogSensitiveData" -Value 1 -PropertyType DWord -Force | Out-Null
if ($prev -ne 1) {
    Write-Host "[dangbei-setup] Enabled EtwLogSensitiveData = 1 (reboot Windows once if Bluetooth voice frames appear truncated)." -ForegroundColor Yellow
} else {
    Write-Host "[dangbei-setup] EtwLogSensitiveData = 1 already enabled." -ForegroundColor Green
}

$taskName = "DangbeiRemoteSuiteETW"
$prevEap = $ErrorActionPreference
$ErrorActionPreference = "Continue"
try {
    $existingTask = Get-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    if ($existingTask) {
        Stop-ScheduledTask -TaskName $taskName -ErrorAction SilentlyContinue
    }
} catch {}
$ErrorActionPreference = $prevEap
Get-Process -Name "dangbei-etw" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue

$action = New-ScheduledTaskAction -Execute $EtwExePath
$trigger = New-ScheduledTaskTrigger -AtLogOn
$principal = New-ScheduledTaskPrincipal -UserId "SYSTEM" -LogonType ServiceAccount -RunLevel Highest
$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -MultipleInstances IgnoreNew
Register-ScheduledTask -TaskName $taskName -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null

Start-ScheduledTask -TaskName $taskName
Write-Host "[dangbei-setup] Registered and started SYSTEM scheduled task '$taskName' -> $EtwExePath" -ForegroundColor Green
