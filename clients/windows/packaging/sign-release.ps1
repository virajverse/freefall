<# Sign the staged Windows executables and rebuild/sign the MSI on a CI runner.
   Secrets are supplied through environment variables and are never arguments. #>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  [Parameter(Mandatory = $true)] [ValidatePattern('^\d+\.\d+\.\d+$')] [string] $Version,
  [string] $WixVersion = "5.0.2"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
$Out = [IO.Path]::GetFullPath((Join-Path $PSScriptRoot "out"))
$ExpectedMsi = Join-Path $Out "Freefall-$Version-x64.msi"
$Msi = (Resolve-Path -LiteralPath $Msi).Path
if ($Msi -ine $ExpectedMsi) { throw "Unexpected MSI path: $Msi" }
if (-not $env:RUNNER_TEMP -or -not $env:FREEFALL_WINDOWS_PFX_BASE64 -or -not $env:FREEFALL_WINDOWS_PFX_PASSWORD) {
  throw "Windows release signing requires RUNNER_TEMP and the PFX signing secrets."
}

$SignTool = Get-Command signtool.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -First 1
if (-not $SignTool) {
  $SdkBin = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
  $SignTool = Get-ChildItem -Path (Join-Path $SdkBin "*\x64\signtool.exe") -File -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -ExpandProperty FullName -First 1
}
if (-not $SignTool) { throw "Windows SDK signtool.exe was not found." }
$Wix = Join-Path $Out ("tools\wix-" + [Uri]::EscapeDataString($WixVersion) + "\wix.exe")
$Stage = Join-Path $Out "stage"
$LicenseRtf = Join-Path $Out "license.rtf"
foreach ($Path in @($Wix, $LicenseRtf, (Join-Path $Stage "bin\freefall-ui.exe"), (Join-Path $Stage "bin\freefall-windows.exe"))) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { throw "Missing release input: $Path" }
}

$Pfx = Join-Path $env:RUNNER_TEMP ("freefall-" + [Guid]::NewGuid().ToString("N") + ".pfx")
$Rebuilt = Join-Path $Out ("freefall-" + [Guid]::NewGuid().ToString("N") + ".msi")
$Before = @{}
Get-ChildItem Cert:\CurrentUser\My | ForEach-Object { $Before[$_.Thumbprint] = $true }
$Imported = @()
function Sign-File([string] $Path, [string] $Thumbprint) {
  & $SignTool sign /sha1 $Thumbprint /s My /fd SHA256 /tr http://timestamp.digicert.com /td SHA256 $Path | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "SignTool could not sign and timestamp $Path" }
  & $SignTool verify /pa /all $Path | Out-Host
  if ($LASTEXITCODE -ne 0) { throw "SignTool could not verify $Path" }
  $Signature = Get-AuthenticodeSignature -LiteralPath $Path
  if ($Signature.Status -ne "Valid" -or -not $Signature.SignerCertificate -or
      $Signature.SignerCertificate.Thumbprint -ine $Thumbprint -or -not $Signature.TimeStamperCertificate) {
    throw "The signature or timestamp on $Path did not verify."
  }
}

try {
  [IO.File]::WriteAllBytes($Pfx, [Convert]::FromBase64String($env:FREEFALL_WINDOWS_PFX_BASE64))
  $Password = ConvertTo-SecureString $env:FREEFALL_WINDOWS_PFX_PASSWORD -AsPlainText -Force
  $Imported = @(Import-PfxCertificate -FilePath $Pfx -CertStoreLocation Cert:\CurrentUser\My -Password $Password)
  Remove-Item Env:FREEFALL_WINDOWS_PFX_BASE64, Env:FREEFALL_WINDOWS_PFX_PASSWORD
  $SigningCert = @($Imported | Where-Object HasPrivateKey)
  if ($SigningCert.Count -ne 1) { throw "The PFX must contain exactly one certificate with a private key." }
  $Thumbprint = $SigningCert[0].Thumbprint.ToUpperInvariant()
  Sign-File (Join-Path $Stage "bin\freefall-ui.exe") $Thumbprint
  Sign-File (Join-Path $Stage "bin\freefall-windows.exe") $Thumbprint

  # Rebuild from the signed binaries so the MSI contains those exact files.
  Push-Location -LiteralPath $Out
  try {
    & $Wix build (Join-Path $PSScriptRoot "Freefall.wxs") -arch x64 -ext "WixToolset.UI.wixext/$WixVersion" `
      -d "Version=$Version" -d "StageDir=$Stage" -d "LicenseRtf=$LicenseRtf" -o $Rebuilt | Out-Host
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $Rebuilt)) { throw "Could not rebuild the MSI from signed binaries." }
  } finally { Pop-Location }
  Sign-File $Rebuilt $Thumbprint
  Move-Item -LiteralPath $Rebuilt -Destination $Msi -Force
  Write-Output $Thumbprint
} finally {
  Remove-Item Env:FREEFALL_WINDOWS_PFX_BASE64, Env:FREEFALL_WINDOWS_PFX_PASSWORD -ErrorAction SilentlyContinue
  foreach ($Cert in $Imported) {
    if (-not $Before.ContainsKey($Cert.Thumbprint)) {
      $CertPath = "Cert:\CurrentUser\My\$($Cert.Thumbprint)"
      if ($Cert.HasPrivateKey) { Remove-Item -LiteralPath $CertPath -DeleteKey -Force -ErrorAction SilentlyContinue }
      else { Remove-Item -LiteralPath $CertPath -Force -ErrorAction SilentlyContinue }
    }
  }
  if (Test-Path -LiteralPath $Pfx) { Remove-Item -LiteralPath $Pfx -Force }
  if (Test-Path -LiteralPath $Rebuilt) { Remove-Item -LiteralPath $Rebuilt -Force }
}
