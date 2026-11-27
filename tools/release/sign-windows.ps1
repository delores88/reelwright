# SignTool uses the local Azure CLI login. The release lead supplies the profile's public
# enhancedKeyUsage value from Azure, which stays stable when the signing certificate rotates.
[CmdletBinding(DefaultParameterSetName='Preflight')]
param(
  [Parameter(Mandatory,ParameterSetName='Preflight')][switch]$Preflight,
  [Parameter(Mandatory,ParameterSetName='Sign')][string[]]$Sign,
  [Parameter(Mandatory,ParameterSetName='VerifyStage')][string]$VerifyStage,
  [Parameter(ParameterSetName='VerifyStage')][string]$Installer,
  [Parameter(Mandatory,ParameterSetName='VerifyUnsigned')][string]$VerifyUnsignedInstaller
)
$ErrorActionPreference = 'Stop'
if ($PSCmdlet.ParameterSetName -eq 'VerifyUnsigned') {
  $signature = Get-AuthenticodeSignature -LiteralPath $VerifyUnsignedInstaller
  if ($signature.Status -ne 'NotSigned') {
    throw "The release notes describe an unsigned installer, but the supplied installer reports $($signature.Status)."
  }
  return
}
$profileEku = $env:RW_SIGNING_PROFILE_EKU
$publicTrust = '1.3.6.1.4.1.311.97.1.0'
if ($profileEku -notmatch '^1\.3\.6\.1\.4\.1\.311\.97\.(\d+\.){2,}\d+$') {
  throw 'Set RW_SIGNING_PROFILE_EKU to the profile-specific Enhanced Key Usage of the Azure reelwright-release profile.'
}

function Confirm-SignedProgram([string]$file) {
  $sig = Get-AuthenticodeSignature -LiteralPath $file
  if ($sig.Status -ne 'Valid' -or $sig.SignatureType -ne 'Authenticode' -or -not $sig.TimeStamperCertificate) {
    throw "Expected a valid timestamped embedded Authenticode signature on $file (status: $($sig.Status))."
  }
  $usage = $sig.SignerCertificate.Extensions | Where-Object { $_.Oid.Value -eq '2.5.29.37' }
  $oids = @($usage.EnhancedKeyUsages | ForEach-Object { $_.Value })
  if ($oids -notcontains $publicTrust -or $oids -notcontains $profileEku) {
    throw "The signer of $file does not match the Reelwright public-trust profile."
  }
}

if ($PSCmdlet.ParameterSetName -eq 'VerifyStage') {
  $engine = Get-Content -LiteralPath (Join-Path $PSScriptRoot 'engine-programs.json') -Raw | ConvertFrom-Json
  if (-not $Installer) { $Installer = Join-Path $VerifyStage 'installer.exe' }
  Confirm-SignedProgram $Installer
  foreach ($name in (@('reelwright.exe','rw-worker.exe') + @($engine.programs.file))) {
    Confirm-SignedProgram (Join-Path $VerifyStage $name)
  }
  return
}

$kit = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
$client = Join-Path ${env:ProgramFiles(x86)} 'Microsoft\ArtifactSigningClientTools'
$tool = $env:RW_SIGNTOOL
if (-not $tool) {
  $tool = Get-ChildItem -Path "$client\**\signtool.exe","$kit\*\x64\signtool.exe" -File -ErrorAction SilentlyContinue |
    Sort-Object { $_.VersionInfo.FileVersionRaw } -Descending | Select-Object -First 1 -ExpandProperty FullName
}
$dlib = $env:RW_SIGNING_DLIB
if (-not $dlib) {
  $nuget = Join-Path $env:USERPROFILE '.nuget\packages\microsoft.artifactsigning.client\1.0.151\bin\x64\Azure.CodeSigning.Dlib.dll'
  $dlib = if (Test-Path -LiteralPath $nuget -PathType Leaf) { $nuget } else { Join-Path $client 'bin\Azure.CodeSigning.Dlib.dll' }
}
if (-not $tool -or -not (Test-Path -LiteralPath $tool -PathType Leaf) -or -not (Test-Path -LiteralPath $dlib -PathType Leaf)) {
  throw 'Install Microsoft.Azure.ArtifactSigningClientTools, or set RW_SIGNTOOL and RW_SIGNING_DLIB to the matching x64 SignTool and Azure.CodeSigning.Dlib.dll.'
}
$metadata = Join-Path $PSScriptRoot 'azure-signing.json'
$config = Get-Content -LiteralPath $metadata -Raw | ConvertFrom-Json
if ($config.Endpoint -notmatch '^https://[a-z0-9-]+\.codesigning\.azure\.net/?$' -or -not $config.CodeSigningAccountName -or -not $config.CertificateProfileName) {
  throw 'Signing metadata must name an Azure Artifact Signing endpoint, account and certificate profile.'
}
if ($Preflight) {
  & az account get-access-token --resource https://codesigning.azure.net --query expires_on -o tsv | Out-Null
  if ($LASTEXITCODE) { throw 'Sign into the authorized Azure account with az login on this build machine.' }
  return
}
$localRuntime = Join-Path $env:USERPROFILE '.reelwright-tools\dotnet-10-x64'
$savedPath, $savedRoot, $savedX64 = $env:PATH, $env:DOTNET_ROOT, $env:DOTNET_ROOT_X64
try {
  if (Test-Path -LiteralPath (Join-Path $localRuntime 'dotnet.exe') -PathType Leaf) {
    $env:DOTNET_ROOT_X64 = $env:DOTNET_ROOT = $localRuntime
    $env:PATH = "$localRuntime;$savedPath"
  }
  foreach ($file in $Sign) {
    & $tool sign /fd SHA256 /tr http://timestamp.acs.microsoft.com /td SHA256 /dlib $dlib /dmdf $metadata $file
    if ($LASTEXITCODE) { throw "Azure signing failed for $file (exit $LASTEXITCODE)." }
    Confirm-SignedProgram $file
  }
} finally {
  $env:PATH = $savedPath
  $env:DOTNET_ROOT = $savedRoot
  $env:DOTNET_ROOT_X64 = $savedX64
}
