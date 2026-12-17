# Freefall Windows Brain + Voice Setup Script
# Installs the Python brain, Groq Whisper support, Edge-TTS, and SpeechRecognition into .venv.
$ErrorActionPreference = "Stop"

$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$Py = Get-Command python -ErrorAction SilentlyContinue
if (-not $Py) {
    Write-Host "Python 3.11+ was not found on PATH. Install Python 3.11+ from https://www.python.org/downloads/ first." -ForegroundColor Red
    exit 1
}

Write-Host "Using Python: $($Py.Source)"
$VenvDir = Join-Path $Here ".venv"
if (-not (Test-Path (Join-Path $VenvDir "Scripts\python.exe"))) {
    Write-Host "Creating virtual environment at $VenvDir..."
    & python -m venv $VenvDir
}

$VenvPip = Join-Path $VenvDir "Scripts\python.exe"
& $VenvPip -m pip install --disable-pip-version-check --upgrade pip

if (Test-Path (Join-Path $Here "pyproject.toml")) {
    Write-Host "Installing local Freefall package + voice engines..."
    & $VenvPip -m pip install --disable-pip-version-check -e "$Here" "edge-tts>=7.0.0" "SpeechRecognition>=3.10.0"
} else {
    Write-Host "Installing Freefall from GitHub + voice engines..."
    & $VenvPip -m pip install --disable-pip-version-check "git+https://github.com/virajverse/freefall.git" "edge-tts>=7.0.0" "SpeechRecognition>=3.10.0"
}

Write-Host ""
Write-Host "Setup complete! Launch freefall-ui.exe now." -ForegroundColor Green
