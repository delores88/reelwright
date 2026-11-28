# Reelwright: find Blender on this Windows computer, or install it for this user (no admin).
#
# Run by Reelwright as a job on a helper (crates/rw-bridge/src/blender_install.rs). It looks for a Blender that is already
# there first. Otherwise it gets Blender's official Windows installer (a copy already on this computer,
# or a download from Blender's mirrors), checks it against the pinned SHA-256 and Blender Foundation's
# signature, and installs it into the user's own Programs folder:
#   %LOCALAPPDATA%\Programs\Blender Foundation\Blender 4.5
# It writes blender.json into -Out: {"found": "existing"|"installed", "blender", "python", "version"};
# that is its only output. Progress goes out as RW_PROGRESS lines, the worker's progress format.
# Plain ASCII on purpose: Windows PowerShell 5.1 reads a script without a byte-order mark as ANSI.
param(
    [Parameter(Mandatory = $true)] [string] $Out,
    [switch] $FindOnly
)
$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$Version = "4.5.10"
$Series = "4.5"
$Sha256 = "38a3f6eed2da970ed14721f8312a8187487a35bb69a1f88bffaadb4e0612c957"
$Size = 360173568
$Name = "blender-$Version-windows-x64.msi"
# Blender's own server refuses scripted downloads, so its mirrors come first. The SHA-256 above is
# what makes any of them safe to use.
$Mirrors = @(
    "https://mirrors.ocf.berkeley.edu/blender/release/Blender$Series",
    "https://mirror.clarkson.edu/blender/release/Blender$Series",
    "https://ftp.halifax.rwth-aachen.de/blender/release/Blender$Series",
    "https://mirrors.dotsrc.org/blender/blender-release/Blender$Series",
    "https://ftp.nluug.nl/pub/graphics/blender/release/Blender$Series",
    "https://mirror.freedif.org/blender/release/Blender$Series",
    "https://download.blender.org/release/Blender$Series"
)

function Say([string] $text) { Write-Output "rw: $text" }
function Step([int] $n, [string] $text) {
    Write-Output ("RW_PROGRESS " + (@{ frame = $n; total = 4; message = $text } | ConvertTo-Json -Compress))
}

# Every Blender 4 or newer in the usual places, newest first.
function Find-Blender {
    $roots = @(
        (Join-Path $env:LOCALAPPDATA "Programs\Blender Foundation"),
        (Join-Path $env:ProgramFiles "Blender Foundation")
    )
    $found = @()
    foreach ($root in $roots) {
        if (-not (Test-Path -LiteralPath $root)) { continue }
        foreach ($dir in Get-ChildItem -LiteralPath $root -Directory) {
            $exe = Join-Path $dir.FullName "blender.exe"
            if (-not (Test-Path -LiteralPath $exe)) { continue }
            $v = (Get-Item -LiteralPath $exe).VersionInfo.ProductVersion
            $series = Get-ChildItem -LiteralPath $dir.FullName -Directory | Where-Object { $_.Name -match '^\d+\.\d+$' } | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
            if (-not $series) { continue }
            $python = Join-Path $series.FullName "python\bin\python.exe"
            if (-not (Test-Path -LiteralPath $python)) { continue }
            if ([version]$series.Name -lt [version]"4.0") { continue }
            $found += [pscustomobject]@{ blender = $exe; python = $python; version = $(if ($v) { $v } else { $series.Name }); series = [version]$series.Name }
        }
    }
    $onPath = Get-Command blender.exe -ErrorAction SilentlyContinue
    if ($onPath) {
        $dir = Split-Path -Parent $onPath.Source
        $series = Get-ChildItem -LiteralPath $dir -Directory | Where-Object { $_.Name -match '^\d+\.\d+$' } | Sort-Object { [version]$_.Name } -Descending | Select-Object -First 1
        if ($series -and [version]$series.Name -ge [version]"4.0") {
            $python = Join-Path $series.FullName "python\bin\python.exe"
            if (Test-Path -LiteralPath $python) {
                $found += [pscustomobject]@{ blender = $onPath.Source; python = $python; version = $series.Name; series = [version]$series.Name }
            }
        }
    }
    $found | Sort-Object series -Descending | Select-Object -First 1
}

function Write-Answer($b, [string] $how) {
    New-Item -ItemType Directory -Force -Path $Out | Out-Null
    $answer = [ordered]@{ found = $how; blender = $b.blender; python = $b.python; version = "$($b.version)" }
    # UTF-8 without a byte-order mark, so any JSON reader takes it.
    [IO.File]::WriteAllText((Join-Path $Out "blender.json"), ($answer | ConvertTo-Json -Compress), (New-Object Text.UTF8Encoding $false))
    Say "Blender $($b.version) at $($b.blender)"
}

function Test-Installer([string] $path) {
    if (-not (Test-Path -LiteralPath $path)) { return $false }
    if ((Get-Item -LiteralPath $path).Length -ne $Size) { return $false }
    return ((Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLower() -eq $Sha256)
}

Step 1 "Looking for Blender"
$have = Find-Blender
if ($have) { Write-Answer $have "existing"; exit 0 }
if ($FindOnly) { Say "No Blender 4 or newer found."; exit 3 }

# A copy of the installer already on this computer is used as is, if it matches.
$cache = Join-Path $env:LOCALAPPDATA "Reelwright\downloads"
New-Item -ItemType Directory -Force -Path $cache | Out-Null
$msi = Join-Path $cache $Name
$known = @($msi, (Join-Path $env:USERPROFILE "Downloads\$Name"))
$use = $known | Where-Object { Test-Installer $_ } | Select-Object -First 1
if ($use) {
    Say "Using the Blender installer already on this computer."
    $msi = $use
} else {
    $part = "$msi.part"
    $got = $false
    $curl = Join-Path $env:SystemRoot "System32\curl.exe"
    foreach ($m in $Mirrors) {
        Step 2 "Downloading Blender $Version (344 MB) from $(([uri]$m).Host)"
        try {
            if (Test-Path -LiteralPath $curl) {
                & $curl --fail --location --silent --show-error --retry 2 --connect-timeout 20 -o $part "$m/$Name"
                if ($LASTEXITCODE -ne 0) { throw "curl exit $LASTEXITCODE" }
            } else {
                Invoke-WebRequest -UseBasicParsing -Uri "$m/$Name" -OutFile $part
            }
            if (Test-Installer $part) { Move-Item -Force -LiteralPath $part -Destination $msi; $got = $true; break }
            Say "That copy didn't match Blender's checksum; trying another mirror."
        } catch {
            Say "That mirror didn't work ($($_.Exception.Message)); trying another."
        }
        Remove-Item -Force -LiteralPath $part -ErrorAction SilentlyContinue
    }
    if (-not $got) { Say "Couldn't download Blender's installer from any mirror."; exit 4 }
}

# The pinned checksum already matched; the signature must be Blender Foundation's too.
Step 3 "Checking the installer"
$sig = Get-AuthenticodeSignature -LiteralPath $msi
if ($sig.Status -ne "Valid" -or $sig.SignerCertificate.Subject -notmatch "O=Blender Foundation") {
    Say "The installer isn't signed by Blender Foundation; not installing it."
    exit 5
}

Step 4 "Installing Blender $Version for this user"
# The installer's log stays on this computer (blender.json is the job's only output).
$log = Join-Path $env:TEMP "reelwright-blender-install.log"
$p = Start-Process -FilePath (Join-Path $env:SystemRoot "System32\msiexec.exe") -ArgumentList @("/i", "`"$msi`"", "/qn", "/norestart", "ALLUSERS=2", "MSIINSTALLPERUSER=1", "/l*v", "`"$log`"") -Wait -PassThru
if ($p.ExitCode -ne 0 -and $p.ExitCode -ne 3010) { Say "Blender's installer stopped with code $($p.ExitCode); its log is $log."; exit 6 }

$have = Find-Blender
if (-not $have) { Say "Blender's installer finished, but Blender isn't where it should be."; exit 7 }
# blender.exe carries no version number; the one just installed is known.
if ("$($have.series)" -eq $Series) { $have.version = $Version }
Write-Answer $have "installed"
exit 0
