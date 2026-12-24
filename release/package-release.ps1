[CmdletBinding()]
param(
    [string]$OutDir = ""
)

$ErrorActionPreference = "Stop"

$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
if (Test-Path $cargoBin) {
    $env:PATH = "$cargoBin;$env:PATH"
}

$repoRoot = Split-Path $PSScriptRoot -Parent
if ([string]::IsNullOrWhiteSpace($OutDir)) {
    $OutDir = Join-Path $repoRoot "dist"
}

$cargoToml = Get-Content (Join-Path $repoRoot "Cargo.toml") -Raw
$verMatch = [regex]::Match($cargoToml, 'version\s*=\s*"([^"]+)"')
$version = if ($verMatch.Success) { $verMatch.Groups[1].Value } else { "0.1.0" }

Write-Host "[dangbei-package] Building release workspace v$version..."
& cargo build --release --workspace --manifest-path (Join-Path $repoRoot "Cargo.toml")
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release failed"
}

$targetRel = Join-Path $repoRoot "target\release"
$suiteExe = Join-Path $targetRel "dangbei-suite.exe"
$etwExe = Join-Path $targetRel "dangbei-etw.exe"
if (-not (Test-Path $suiteExe)) { throw "Missing $suiteExe" }
if (-not (Test-Path $etwExe)) { throw "Missing $etwExe" }

$pkgName = "dangbei-remote-suite-v$version-win-x64"
$stageDir = Join-Path $OutDir $pkgName
if (Test-Path $stageDir) {
    Remove-Item -Path $stageDir -Recurse -Force
}
New-Item -ItemType Directory -Path $stageDir -Force | Out-Null

Copy-Item $suiteExe -Destination (Join-Path $stageDir "dangbei-suite.exe") -Force
Copy-Item $etwExe -Destination (Join-Path $stageDir "dangbei-etw.exe") -Force
Copy-Item (Join-Path $repoRoot "README.md") -Destination (Join-Path $stageDir "README.md") -Force

$relDst = Join-Path $stageDir "release"
New-Item -ItemType Directory -Path $relDst -Force | Out-Null
Copy-Item (Join-Path $PSScriptRoot "*.ps1") -Destination $relDst -Force

$assetsDst = Join-Path $stageDir "assets"
New-Item -ItemType Directory -Path $assetsDst -Force | Out-Null
Copy-Item (Join-Path $repoRoot "assets\*") -Destination $assetsDst -Force

$zipPath = Join-Path $OutDir "$pkgName.zip"
if (Test-Path $zipPath) {
    Remove-Item $zipPath -Force
}
Compress-Archive -Path (Join-Path $stageDir "*") -DestinationPath $zipPath -CompressionLevel Optimal

Write-Host "[dangbei-package] Created $zipPath" -ForegroundColor Green
Get-Item $zipPath, $suiteExe, $etwExe | Format-Table Name, Length, FullName -AutoSize
