# One command that rebuilds the whole Marketplace package from the current checkout:
#   powershell -File tools/release/package.ps1 [-Out <new folder>] [-SkipBuild] [-DryRun]
# Result: <Out>\ holds the installer (Marketplace name), deloresai.manifest.json, payload.cdx.json,
# THIRD-PARTY-NOTICES.txt, RELEASE-NOTES.md, SHA256SUMS and TODO-LEAD.txt. Nothing is uploaded or published.
# Also regenerates tools/release/release-input.json and tools/release/licenses/ (commit them).
# Needs: Rust, cargo-tauri 2, Node, 7-Zip 26.03 x64, gh (unless RW_RELEASE_LOCAL_ONLY=1), Python, the Tauri NSIS cache.
# Signing is opt-in (RW_SIGN_WINDOWS=1; 0.1.1 ships unsigned). For a signed release, sign in with az login on the
# build machine and set RW_SIGNING_PROFILE_EKU to the approved reelwright-release profile's properties.enhancedKeyUsage.
# Run this script after updating the version in app/src-tauri/tauri.conf.json.
# Needs RW_MARKETPLACE_DIR: the Marketplace checkout (its Syft config, and the dry run's checks).
# Optional: RW_LINKEDIN_CLIENT_ID_FILE names the build host's public LinkedIn registration file.
# -SkipBuild uses the registration already embedded in and recorded for the staged host.
# build.ps1 uses sign-windows.ps1 and the checked-in azure-signing.json metadata.
param(
  [string]$Out = '',
  [switch]$SkipBuild,   # reuse the staged build from an earlier run (same -Out)
  [string]$BuiltApp = '', # original app build directory when reusing a stage in an isolated checkout
  [switch]$DryRun       # also run rw-release dry-run when the pinned Marketplace checkout exists
)
$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$guard = 'D:/PhaseForge-claude/scripts/buildlock.py'
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'DeloresStudio\release-target' }
if (-not $Out) { $Out = Join-Path $repo ("dist-release\" + (Get-Date -Format 'yyyyMMdd-HHmmss')) }
$Out = [IO.Path]::GetFullPath($Out)
$stage = Join-Path $Out '_stage'
function Check($what) { if ($LASTEXITCODE) { throw "$what failed ($LASTEXITCODE)" } }
# The Marketplace checkout: gen_release.mjs reads its Syft config and -DryRun runs against it. Required, with no default.
$market = $env:RW_MARKETPLACE_DIR
if (-not $market) { throw 'RW_MARKETPLACE_DIR is not set. Set it to the Marketplace checkout (the folder with services/validation/syft.yaml) and run again.' }
# The laptop's build guard waits for free memory. The build PC (256 GB) has no guard script, so commands run directly there.
function Invoke-Guarded {
  if (Test-Path -LiteralPath $guard) { python -I $guard -- @args }
  else { $exe, $rest = $args; & $exe @rest }
}

$portableTools = Join-Path $env:LOCALAPPDATA 'DeloresStudio/tools'
if (Test-Path -LiteralPath $portableTools -PathType Container) {
  $env:PATH = $portableTools + [IO.Path]::PathSeparator + $env:PATH
}
$dryExit = 0
# 1. Secret-pattern rule over every committed and untracked file (fails the package on a hit).
python -I "$repo\tools\release\secret_scan.py" $repo --tree worktree
$secretHits = $LASTEXITCODE

# 2. Build, under the build guard (one lock for the whole build; build.ps1 does not nest it).
if (-not $SkipBuild) {
  Invoke-Guarded powershell -NoProfile -File "$repo\tools\release\build.ps1" -Stage $stage; Check 'build'
}

# 2b. The staged component manager accepts exactly the staged catalog (its SHA-256 is compiled in) and
#     refuses a one-byte change. Writes _stage\catalog-check.json, which gen_release.mjs requires.
$version = (Get-Content -LiteralPath "$repo\app\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json).version
# Signing is opt-in (RW_SIGN_WINDOWS=1; see build.ps1): only a signed build's stage is checked for signatures here.
if ($env:RW_SIGN_WINDOWS -eq '1') {
  & "$PSScriptRoot\sign-windows.ps1" -VerifyStage $stage
}
python -I "$repo\tools\release\check_catalog_pin.py" $stage; Check 'catalog pin check'

# 3. Paperwork: manifest, SBOM, notices, release notes, SHA-256 list.
$gen = @("$repo\tools\release\gen_release.mjs", '--installer', "$stage\installer.exe", '--exes', $stage, '--out', $Out)
if ($BuiltApp) { $gen += @('--built-app', $BuiltApp) }
# The generator invokes cargo metadata for the shipped Windows dependency graph.
Invoke-Guarded node @gen; Check 'generate'

# 4. Optional: the Marketplace-mirroring dry run (needs gitleaks, syft, grype, 7-Zip at the pinned versions).
if ($DryRun) {
  $dry = Join-Path $Out 'dry-run'
  Invoke-Guarded cargo run --release --locked --manifest-path "$repo\tools\release\Cargo.toml" -- dry-run $repo $market $dry (Join-Path $Out (Get-ChildItem $Out -Filter 'Reelwright_*_x64-setup.exe').Name)
  $dryExit = $LASTEXITCODE
  Write-Host "dry run exit code $dryExit (0 = all 18 checks pass); report in $dry\dry-run.json"
}
$malware = 'MALWARE SCANNING (ClamAV) IS NOT COVERED LOCALLY. The Marketplace runs it on the installer and its contents at admission; no local check here does, so a passing local run is not an admission-equivalent result.'
Add-Content (Join-Path $Out 'TODO-LEAD.txt') "NOT COVERED: $malware"
Write-Host "NOTE: $malware"
Write-Host "local package files: $Out"
if ($secretHits) {
  Add-Content (Join-Path $Out 'TODO-LEAD.txt') 'BLOCKER: the secret-pattern scan found hits (see package.ps1 output); the Marketplace would reject this source.'
  Write-Host 'BLOCKED: secret-pattern hits above must be fixed before submitting.'
  exit 3
}
exit $dryExit
