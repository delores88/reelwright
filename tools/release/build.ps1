# Builds the Windows x64 NSIS installer. Run it through package.ps1, which runs it under the build guard when
# RW_BUILD_GUARD names one (tools/release/build-guard.ps1) and directly when it names none (the build PC):
#   python -I $env:RW_BUILD_GUARD -- powershell -File tools/release/build.ps1 -Stage <dir>
#   powershell -File tools/release/build.ps1 -Stage <dir>
# It builds rw-worker and every film-engine program listed in engine-programs.json (rw, rw-agents, rw-agent-mcp,
# rw-voice, rw-motion, rw-pronounce, rw-components) from this checkout with
# cargo auditable, stages them (and the bundled resources listed there) in app/stage/bin, which tauri.conf.json
# bundles as <install>\bin\, runs `cargo tauri build` for whatever app is currently in app/, then copies the
# installer and every program into -Stage straight away and records one build provenance for all of them.
#
# rw-components: built without RW_COMPONENT_PUBLIC_KEY_HEX, its build script compiles in the SHA-256 of
# components/vendor.windows-x64.json, the catalog staged beside it; package.ps1 then proves the staged pair
# with check_catalog_pin.py. Setting the variable makes a signature-checking build instead (docs/RELEASE-KEYS.md).
#
# Code signing is opt-in (0.1.1 ships unsigned, the owner's call, 2026-11-25): set RW_SIGN_WINDOWS=1, with Azure Trusted Signing
# configured (tools/release/azure-signing.json, an Azure CLI login, RW_SIGNING_PROFILE_EKU; sign-windows.ps1 checks
# them first), to sign the installer and all nine programs. Without it the build is unsigned, the installer is
# checked to be unsigned, and the manifest and release notes say so.
#
# CARGO_TARGET_DIR: never the shared developer target (%LOCALAPPDATA%\DeloresStudio\target): the
# developer engine paths in rw_studio::tools read release programs from there, so a release build would replace
# the programs other work is running. The default is a separate release target folder.
#
# Skia (rw-motion): the skia-bindings build script fetches a prebuilt Skia archive unless SKIA_BINARIES_URL names
# one. Set RW_SKIA_ARCHIVE to a local skia-<version>-release.tar.gz to build offline; its SHA-256 is recorded.
# -PrivateYouTubeClient builds a laptop-only installer into a new
# %LOCALAPPDATA%\Reelwright\private-youtube-NAME directory. The normal build uses public client IDs.
param([Parameter(Mandatory)][string]$Stage, [switch]$PrivateYouTubeClient)
$ErrorActionPreference = 'Stop'
$Stage = [IO.Path]::GetFullPath($Stage)
if (Test-Path Env:RW_YOUTUBE_CLIENT_SECRET) {
  throw 'Remove RW_YOUTUBE_CLIENT_SECRET from the process environment before building. The private build uses Windows Credential Manager.'
}
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path
$oauth = Get-Content -LiteralPath "$PSScriptRoot\oauth-clients.json" -Raw | ConvertFrom-Json
# Release builds take LinkedIn's public ID only from an explicitly selected build-host file.
Remove-Item Env:RW_LINKEDIN_CLIENT_ID -ErrorAction SilentlyContinue
$linkedinClient = $null
if ($env:RW_LINKEDIN_CLIENT_ID_FILE) {
  $inputFile = Get-Item -LiteralPath $env:RW_LINKEDIN_CLIENT_ID_FILE
  if ($inputFile -isnot [IO.FileInfo] -or $inputFile.Length -gt 256 -or
      $inputFile.FullName.StartsWith($repo + '\', [StringComparison]::OrdinalIgnoreCase)) {
    throw 'Use a small file outside the checkout containing only the approved LinkedIn public client ID.'
  }
  $linkedinClient = [IO.File]::ReadAllText($inputFile.FullName).Trim()
  if ($linkedinClient -cnotmatch '\A[A-Za-z0-9]{1,128}\z') { throw 'Invalid LinkedIn public client ID file.' }
  $sha = [Security.Cryptography.SHA256]::Create()
  try {
    $digest = [BitConverter]::ToString($sha.ComputeHash([Text.Encoding]::ASCII.GetBytes($linkedinClient))).Replace('-', '')
  } finally { $sha.Dispose() }
  if ($digest -ine $oauth.linkedinClientIdSha256) { throw 'The LinkedIn public client ID does not match the approved release registration.' }
}
$shared = [IO.Path]::GetFullPath((Join-Path $env:LOCALAPPDATA 'DeloresStudio\target')).TrimEnd('\')
if (-not $env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR = Join-Path $env:LOCALAPPDATA 'DeloresStudio\release-target' }
$target = [IO.Path]::GetFullPath($env:CARGO_TARGET_DIR).TrimEnd('\')
if ($target -ieq $shared) { throw "Refusing to build release programs into the shared developer target $shared. Set CARGO_TARGET_DIR to a release folder." }
function Step($what, [scriptblock]$do) { Write-Host "== $what"; & $do; if ($LASTEXITCODE) { throw "$what failed ($LASTEXITCODE)" } }
$version = (Get-Content "$repo\app\src-tauri\tauri.conf.json" -Raw | ConvertFrom-Json).version
$signedRelease = -not $PrivateYouTubeClient -and $env:RW_SIGN_WINDOWS -eq '1'
$signWindows = Join-Path $PSScriptRoot 'sign-windows.ps1'
if ($signedRelease) {
  & $signWindows -Preflight
  $seven = Join-Path $env:LOCALAPPDATA 'DeloresStudio\tools\7z.exe'
  if (-not (Test-Path -LiteralPath $seven -PathType Leaf)) { $seven = (Get-Command 7z.exe -ErrorAction Stop).Source }
  if (-not ((& $seven i) -match '^7-Zip 26\.03 \(x64\)')) { throw '7-Zip 26.03 x64 is required.' }
}
$privateHelper = Join-Path $repo 'tools\release\private_youtube_host.py'
if ($PrivateYouTubeClient) {
  $Stage = [IO.Path]::GetFullPath($Stage)
  Step 'prepare private release directory' { python -I -B $privateHelper prepare $Stage }
}
# The shipped programs must embed their dependency lists (cargo-auditable) so the payload SBOM scan can read them.
cargo auditable --version | Out-Null
if ($LASTEXITCODE) { throw 'cargo-auditable is required: cargo install cargo-auditable --locked' }
$engine = Get-Content "$repo\tools\release\engine-programs.json" -Raw | ConvertFrom-Json

Push-Location "$repo\app"
try { Step 'npm ci' { npm ci --no-audit --no-fund } } finally { Pop-Location }
# The interface is bundled into the program; ship its production package list as plain files too (third-party/npm).
Step 'stage npm evidence' { node "$repo\tools\release\stage_npm.mjs" "$repo\app" "$repo\app\stage\third-party\npm" }
$extra = "$repo\app\stage\tauri.release.json"
Set-Content $extra '{"bundle":{"resources":{"../stage/third-party/":"third-party/"}}}' -Encoding ascii

# Every program from this checkout, through cargo auditable, into the release target.
Push-Location $repo
try { Step 'cargo build rw-worker' { cargo auditable build --release --locked -p rw-worker } } finally { Pop-Location }
if ($env:RW_SKIA_ARCHIVE) {
  $skia = (Resolve-Path -LiteralPath $env:RW_SKIA_ARCHIVE).Path
  # skia-bindings strips the literal file:// prefix and reads the rest as a path.
  $env:SKIA_BINARIES_URL = 'file://' + ($skia -replace '\\', '/')
  Write-Host "Skia: local archive $skia"
} else { Write-Host 'Skia: RW_SKIA_ARCHIVE not set; skia-bindings fetches its prebuilt archive itself' }
$skiaOutputs = [System.Collections.Generic.HashSet[string]]::new()
$missingPrograms = @()
foreach ($p in $engine.programs) {
  if ($p.needs -and -not [Environment]::GetEnvironmentVariable($p.needs)) {
    $missingPrograms += $p.file
    Write-Warning "NOT BUILT: $($p.file) needs $($p.needs) ($($p.role)); the installer will not carry it"
    continue
  }
  Push-Location $repo
  try {
    Step "cargo build $($p.bin)" {
      if ($p.bin -eq 'rw-motion') {
        # Cargo names the exact native output used by this build, including for fresh artifacts.
        cargo auditable build --release --locked --manifest-path "$repo\$($p.manifest)" --bin $p.bin --message-format=json-render-diagnostics |
          ForEach-Object {
            $message = ConvertFrom-Json -InputObject $_
            if ($message.reason -eq 'build-script-executed' -and $message.package_id -match '(?:#|^)skia-bindings(?:@| )') {
              [void]$skiaOutputs.Add((Join-Path $message.out_dir 'skia'))
            }
          }
      } else {
        cargo auditable build --release --locked --manifest-path "$repo\$($p.manifest)" --bin $p.bin
      }
    }
  } finally { Pop-Location }
}

# app/stage/bin holds exactly what the installer's bin\ gets: no file from an earlier build survives.
$bin = "$repo\app\stage\bin"
if (Test-Path -LiteralPath $bin) { Remove-Item -LiteralPath $bin -Recurse -Force }
New-Item -ItemType Directory -Force $bin | Out-Null
Copy-Item "$target\release\rw-worker.exe" "$bin\rw-worker.exe" -Force
foreach ($p in $engine.programs) { if ($missingPrograms -notcontains $p.file) { Copy-Item "$target\release\$($p.file)" "$bin\$($p.file)" -Force } }
$missingResources = @()
foreach ($r in $engine.resources) {
  $src = Join-Path $repo $r.source
  $dest = Join-Path $bin ($r.file -replace '/', '\')
  if (Test-Path -LiteralPath $src -PathType Leaf) {
    New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null
    Copy-Item -LiteralPath $src $dest -Force
  }
  else { $missingResources += $r.source; Write-Warning "NOT BUNDLED: $($r.source) is not in this checkout ($($r.role)); the installer will not carry bin\$($r.file)" }
}

# Compile the registration into the desktop host. Without the build-host file LinkedIn stays on guided export.
if ($oauth.RW_YOUTUBE_CLIENT_ID) { $env:RW_YOUTUBE_CLIENT_ID = $oauth.RW_YOUTUBE_CLIENT_ID }
else { Remove-Item Env:RW_YOUTUBE_CLIENT_ID -ErrorAction SilentlyContinue }
if ($linkedinClient) { $env:RW_LINKEDIN_CLIENT_ID = $linkedinClient }

Push-Location "$repo\app"
try {
  if ($PrivateYouTubeClient) {
    # The bundler stamps its NSIS kind into the host. Start with that exact public host,
    # then run the final bundle from a fresh private target with the credential resource.
    Step 'build unsigned public-ID NSIS reference' { cargo tauri build --ci --no-sign --bundles nsis --runner "$repo\tools\release\auditable-runner.cmd" --config $extra }
    $publicInstaller = "$target\release\bundle\nsis\Reelwright_${version}_x64-setup.exe"
    $privateWork = Join-Path $Stage '.bundle-work'
    $savedTarget = $env:CARGO_TARGET_DIR
    try {
      Step 'bind native client registration to a private copy' {
        python -I -B $privateHelper embed $Stage $publicInstaller $oauth.RW_YOUTUBE_CLIENT_ID
      }
      $boundHash = (Get-FileHash -LiteralPath "$privateWork\release\reelwright.exe" -Algorithm SHA256).Hash
      $env:CARGO_TARGET_DIR = $privateWork
      Step 'bundle verified private host' { cargo tauri bundle --ci --no-sign --bundles nsis --config $extra }
      Step 'check private host inside NSIS' { python -I -B $privateHelper verify $Stage $version $boundHash }
      Move-Item -LiteralPath "$privateWork\release\reelwright.exe" -Destination (Join-Path $Stage 'reelwright.exe')
      Move-Item -LiteralPath "$privateWork\release\bundle\nsis\Reelwright_${version}_x64-setup.exe" -Destination (Join-Path $Stage 'installer.exe')
    } finally {
      $env:CARGO_TARGET_DIR = $savedTarget
      Step 'clear private bundling intermediates' { python -I -B $privateHelper cleanup $Stage }
    }
  } elseif ($signedRelease) {
    if ($missingPrograms.Count) { throw 'A signed release must include all engine programs.' }
    $sidecars = @(@('rw-worker.exe') + @($engine.programs.file) | ForEach-Object { Join-Path $bin $_ })
    & $signWindows -Sign $sidecars

    # Tauri patches its bundle-type marker before writing NSIS and restores Cargo's host
    # afterwards. Extract the NSIS-stamped host, then bundle a signed private copy of it.
    # The unsigned intermediate stays in a fresh, temporary directory on this build PC.
    $savedTarget = $env:CARGO_TARGET_DIR
    $tmpRoot = [IO.Path]::GetFullPath([IO.Path]::GetTempPath())
    $work = New-Item -ItemType Directory -Path (Join-Path $tmpRoot ("rw-sign-" + [Guid]::NewGuid().ToString('N')))
    try {
      Step 'compile public host' { cargo tauri build --ci --no-bundle --runner "$repo\tools\release\auditable-runner.cmd" --config $extra }
      $env:CARGO_TARGET_DIR = $work.FullName
      $release = (New-Item -ItemType Directory -Path (Join-Path $work.FullName 'release')).FullName
      $hostExe = Join-Path $release 'reelwright.exe'
      $installer = Join-Path $release "bundle\nsis\Reelwright_${version}_x64-setup.exe"
      Copy-Item -LiteralPath "$target\release\reelwright.exe" -Destination $hostExe
      Step 'prepare NSIS-stamped host' { cargo tauri bundle --ci --no-sign --bundles nsis --config $extra }
      $stamped = Join-Path $work.FullName 'stamped'
      Step 'extract stamped host' { & $seven e -tNsis -spd -y "-o$stamped" -- $installer reelwright.exe }
      Copy-Item -LiteralPath "$stamped\reelwright.exe" -Destination $hostExe -Force
      & $signWindows -Sign $hostExe
      $signedHostHash = (Get-FileHash -LiteralPath $hostExe).Hash
      Step 'bundle signed programs' { cargo tauri bundle --ci --no-sign --bundles nsis --config $extra }
      & $signWindows -Sign $installer
      $unpacked = Join-Path $work.FullName 'verified'
      $members = @('reelwright.exe') + @($sidecars | ForEach-Object { 'bin\' + [IO.Path]::GetFileName($_) })
      Step 'extract final signed programs' { & $seven x -tNsis -spd -y -bso0 "-o$unpacked" -- $installer @members }
      if ((Get-FileHash -LiteralPath "$unpacked\reelwright.exe").Hash -ne $signedHostHash) {
        throw 'NSIS changed the signed host.'
      }
      foreach ($file in $sidecars) {
        $member = Join-Path "$unpacked\bin" ([IO.Path]::GetFileName($file))
        if ((Get-FileHash -LiteralPath $member).Hash -ne (Get-FileHash -LiteralPath $file).Hash) {
          throw "NSIS changed the signed program $file."
        }
      }
      New-Item -ItemType Directory -Force $Stage | Out-Null
      Copy-Item -LiteralPath $installer -Destination (Join-Path $Stage 'installer.exe') -Force
      Copy-Item -LiteralPath "$unpacked\reelwright.exe" -Destination (Join-Path $Stage 'reelwright.exe') -Force
    } finally {
      $env:CARGO_TARGET_DIR = $savedTarget
      $actual = (Resolve-Path -LiteralPath $work.FullName).Path
      if ([IO.Path]::GetDirectoryName($actual) -ine $tmpRoot.TrimEnd('\') -or $work.Name -notmatch '^rw-sign-[a-f0-9]{32}$') {
        throw "Unexpected signing work directory: $actual"
      }
      Remove-Item -LiteralPath $actual -Recurse -Force
    }
  } else {
    Step 'cargo tauri build (nsis)' { cargo tauri build --ci --no-sign --bundles nsis --runner "$repo\tools\release\auditable-runner.cmd" --config $extra }
    $installer = "$target\release\bundle\nsis\Reelwright_${version}_x64-setup.exe"
    if (-not (Test-Path -LiteralPath $installer)) { throw "installer not found: $installer" }
    New-Item -ItemType Directory -Force $Stage | Out-Null
    Copy-Item -LiteralPath $installer "$Stage\installer.exe" -Force
    Copy-Item -LiteralPath "$target\release\reelwright.exe" "$Stage\reelwright.exe" -Force
  }
} finally { Pop-Location }
# Every staged file keeps its place below bin\ (assets\voice\..., components\...).
Get-ChildItem -LiteralPath $bin -File -Recurse | ForEach-Object {
  $rel = $_.FullName.Substring($bin.Length + 1)
  $dest = Join-Path $Stage $rel
  New-Item -ItemType Directory -Force (Split-Path $dest) | Out-Null
  Copy-Item -LiteralPath $_.FullName $dest -Force
}
# Bind the notice to the library that supplied rw-motion's link inputs. A directory left in
# the target by another profile or component build must not select a different notice.
if ($skiaOutputs.Count -ne 1) { throw "Expected one active skia-bindings output from rw-motion, found $($skiaOutputs.Count)." }
$skiaOutput = @($skiaOutputs)[0]
$skiaLicense = Join-Path $skiaOutput 'LICENSE_SKIA'
if (-not (Test-Path -LiteralPath $skiaLicense -PathType Leaf)) { throw "Missing native Skia license in the rw-motion build output." }
New-Item -ItemType Directory -Force "$Stage\native" | Out-Null
Copy-Item -LiteralPath $skiaLicense "$Stage\native\LICENSE_SKIA" -Force
# The Tauri CLI can rewrite line endings in src-tauri/Cargo.toml; keep the tree clean.
git -C $repo diff --quiet --ignore-space-at-eol -- app/src-tauri/Cargo.toml
if ($LASTEXITCODE -eq 0) { git -C $repo checkout -- app/src-tauri/Cargo.toml 2>$null }
$global:LASTEXITCODE = 0
Step 'record build provenance' { node "$repo\tools\release\provenance.mjs" $Stage $skiaOutput }
Write-Host "staged installer and programs in $Stage"
if ($missingResources.Count -or $missingPrograms.Count) { Write-Warning "Installer built WITHOUT: $((@($missingPrograms) + @($missingResources)) -join ', ') (TODO-LEAD.txt will say so)" }
