# Builds dist\Record Player\Record Player.exe
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Invoke-Step($File, $Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$File failed ($LASTEXITCODE)" }
}

if (-not (Test-Path .venv)) { Invoke-Step python @("-m", "venv", ".venv") }
$py = ".venv\Scripts\python.exe"
Invoke-Step $py @("-m", "pip", "install", "-q", "--disable-pip-version-check", "-r", "requirements.txt", "pyinstaller")

Push-Location ui
try {
    if (-not (Test-Path node_modules)) { Invoke-Step npm.cmd @("ci", "--no-audit", "--no-fund") }
    Invoke-Step npm.cmd @("run", "build")
} finally { Pop-Location }

Invoke-Step $py @(
    "-m", "PyInstaller", "app.py", "--name", "Record Player", "--noconfirm", "--clean",
    "--windowed", "--icon", "assets\icon.ico", "--log-level", "WARN",
    "--add-data", "ui\dist;ui\dist", "--add-data", "assets\icon.ico;assets",
    "--collect-data", "discord", "--collect-all", "davey",
    "--collect-all", "shazamio", "--collect-all", "shazamio_core",
    "--collect-all", "pyvirtualcam", "--collect-all", "windows_capture"
)
Write-Host "Built dist\Record Player\Record Player.exe"
