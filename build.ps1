# Builds dist\Record Player.exe
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$env:Path += ";$env:USERPROFILE\.cargo\bin;$env:ProgramFiles\CMake\bin"

foreach ($tool in @{ cargo = "Rustlang.Rustup"; cmake = "Kitware.CMake"; npm = "OpenJS.NodeJS.LTS" }.GetEnumerator()) {
    if (-not (Get-Command $tool.Key -ErrorAction SilentlyContinue)) {
        throw "$($tool.Key) is missing. Install it with: winget install $($tool.Value)"
    }
}

function Invoke-Step($File, $Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File failed ($LASTEXITCODE)" }
}

Push-Location ui
try {
    if (-not (Test-Path node_modules)) { Invoke-Step npm.cmd @("ci", "--no-audit", "--no-fund") }
    Invoke-Step npm.cmd @("run", "build")
} finally { Pop-Location }

# Keep this PC's user folder out of the paths Rust puts in the exe
$env:CARGO_ENCODED_RUSTFLAGS = "--remap-path-prefix=$env:USERPROFILE=~"
Invoke-Step cargo @("build", "--release", "--manifest-path", "src-tauri\Cargo.toml", "--features", "tauri/custom-protocol")
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item "src-tauri\target\release\record-player.exe" "dist\Record Player.exe" -Force
Write-Host "Built dist\Record Player.exe"
