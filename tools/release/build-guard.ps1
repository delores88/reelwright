# The build guard, when this machine has one. RW_BUILD_GUARD names a Python script that runs the command given
# after `--` once the machine has room for it (a laptop's guard waits for free memory). Unset, as on the build PC
# (256 GB, no guard), commands run directly. package.ps1 runs the whole build through Invoke-Guarded; dot-source
# this file to do the same by hand:
#   . tools/release/build-guard.ps1; Invoke-Guarded cargo build --locked --release
# Either way $LASTEXITCODE is the command's own.
function Invoke-Guarded {
  $guard = $env:RW_BUILD_GUARD
  if ($guard) {
    if (-not (Test-Path -LiteralPath $guard -PathType Leaf)) {
      throw "RW_BUILD_GUARD names $guard, which is not a file. Set it to the build guard script, or remove it to build without one."
    }
    python -I $guard -- @args
  } else {
    $exe, $rest = $args
    & $exe @rest
  }
}
