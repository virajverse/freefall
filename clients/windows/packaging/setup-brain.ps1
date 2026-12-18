# Freefall Windows Brain + Voice Setup Script
# Installs the Python brain, Groq Whisper support, Edge-TTS, and SpeechRecognition into .venv.
param([string] $SourceRef = "__FREEFALL_SOURCE_REF__")
$ErrorActionPreference = "Stop"

$Here = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = [IO.Path]::GetFullPath((Join-Path $Here "..\..\.."))
$IsCheckout = (Test-Path -LiteralPath (Join-Path $RepoRoot "pyproject.toml")) -and
    (Test-Path -LiteralPath (Join-Path $RepoRoot "clients\windows\packaging\setup-brain.ps1"))
$InstallRoot = if ($IsCheckout) { $RepoRoot } else { $Here }
$Py = Get-Command python -ErrorAction SilentlyContinue
if (-not $Py) {
    Write-Host "Python 3.11+ was not found on PATH. Install Python 3.11+ from https://www.python.org/downloads/ first." -ForegroundColor Red
    exit 1
}

Write-Host "Using Python: $($Py.Source)"
$VenvDir = Join-Path $InstallRoot ".venv"
if (-not (Test-Path (Join-Path $VenvDir "Scripts\python.exe"))) {
    Write-Host "Creating virtual environment at $VenvDir..."
    & python -m venv $VenvDir
    if ($LASTEXITCODE -ne 0) { throw "Could not create the Python virtual environment." }
}

$VenvPip = Join-Path $VenvDir "Scripts\python.exe"
& $VenvPip -m pip install --disable-pip-version-check --upgrade pip
if ($LASTEXITCODE -ne 0) { throw "Could not update pip in the virtual environment." }

if ($IsCheckout) {
    Write-Host "Installing local Freefall package + voice engines..."
    & $VenvPip -m pip install --disable-pip-version-check -e "${RepoRoot}[windows-voice]"
    if ($LASTEXITCODE -ne 0) { throw "Pinned Windows voice dependencies could not be installed from the checkout." }
} else {
    if ($SourceRef -notmatch '^[0-9a-fA-F]{40}$') {
        throw "Portable setup requires the release commit. Use the setup script from the release or pass -SourceRef with the full commit SHA."
    }
    Write-Host "Installing Freefall from GitHub + voice engines..."
    & $VenvPip -m pip install --disable-pip-version-check "freefall[windows-voice] @ git+https://github.com/virajverse/freefall.git@$SourceRef"
    if ($LASTEXITCODE -ne 0) { throw "Pinned Windows voice dependencies could not be installed from GitHub." }
}

$VoiceStatus = & $VenvPip -I -B -c "import edge_tts, speech_recognition; print('Edge-TTS and Free Google STT ready')"
if ($LASTEXITCODE -ne 0) { throw "Voice engine import check failed: $VoiceStatus" }
Write-Host $VoiceStatus

Write-Host ""
Write-Host "Setup complete! Launch freefall-ui.exe now." -ForegroundColor Green
