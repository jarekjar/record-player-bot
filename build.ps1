# Builds dist\Record Player.exe
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot
$env:Path += ";$env:USERPROFILE\.cargo\bin;$env:ProgramFiles\CMake\bin"

foreach ($tool in @{ cargo = "Rustlang.Rustup"; cmake = "Kitware.CMake" }.GetEnumerator()) {
    if (-not (Get-Command $tool.Key -ErrorAction SilentlyContinue)) {
        throw "$($tool.Key) is missing. Install it with: winget install $($tool.Value)"
    }
}

function Invoke-Step($File, $Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File failed ($LASTEXITCODE)" }
}

# Keep this PC's user folder out of the paths that Rust and C put in the exe
$env:CL = "/d1trimfile:`"$env:USERPROFILE`""
# Build the Visual C++ runtime into the exe, so it opens on PCs that don't have it
$env:CARGO_ENCODED_RUSTFLAGS = @("--remap-path-prefix=$env:USERPROFILE=~", "-Ctarget-feature=+crt-static") -join [char]0x1f
Invoke-Step cargo @("build", "--release")
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item "target\release\record-player.exe" "dist\Record Player.exe" -Force
Write-Host "Built dist\Record Player.exe"
