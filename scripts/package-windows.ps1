# 打包 Windows 发行包：release 构建 → 生成 dist/json-editor-<版本>-windows-<arch>.zip
$ErrorActionPreference = "Stop"

$RootDir = Split-Path -Parent $PSScriptRoot
Set-Location $RootDir

$versionLine = Select-String -Path "Cargo.toml" -Pattern '^version = "(.+)"' | Select-Object -First 1
if (-not $versionLine) {
    throw "无法从 Cargo.toml 读取版本号"
}
$Version = $versionLine.Matches[0].Groups[1].Value
$Arch = "x64"

$DistDir = Join-Path $RootDir "dist"
$ExePath = Join-Path $RootDir "target\release\json-editor.exe"
$ZipPath = Join-Path $DistDir "json-editor-$Version-windows-$Arch.zip"

Write-Host "==> 构建 release（v$Version）"
cargo build --release
if ($LASTEXITCODE -ne 0) {
    throw "cargo build 失败"
}

if (-not (Test-Path $ExePath)) {
    throw "未找到构建产物：$ExePath"
}

Write-Host "==> 生成 zip"
New-Item -ItemType Directory -Force -Path $DistDir | Out-Null
if (Test-Path $ZipPath) {
    Remove-Item $ZipPath
}
Compress-Archive -Path $ExePath -DestinationPath $ZipPath

Write-Host "完成："
Write-Host "  $ZipPath"