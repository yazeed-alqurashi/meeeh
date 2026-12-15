# Release build of meeeh.exe with machine paths (user folder, project folder) stripped from the binary.
#   powershell -File tools\build-release.ps1              # personal build (embedded artwork)
#   powershell -File tools\build-release.ps1 -Public      # shareable build without the artwork (target\public)
param([switch]$Public)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $HOME '.cargo' }
$rustupHome = if ($env:RUSTUP_HOME) { $env:RUSTUP_HOME } else { Join-Path $HOME '.rustup' }
# CARGO_ENCODED_RUSTFLAGS uses 0x1F separators, so paths with spaces stay intact.
$flags = @('-C', 'target-feature=+crt-static',
    "--remap-path-prefix=$cargoHome=cargo",
    "--remap-path-prefix=$rustupHome=rustup",
    "--remap-path-prefix=$root=meeeh")
$env:CARGO_ENCODED_RUSTFLAGS = $flags -join [char]0x1F
$args = @('build', '--release', '--bin', 'meeeh')
$target = Join-Path $root 'target'
if ($Public) { $target = Join-Path $root 'target\public'; $env:CARGO_TARGET_DIR = $target }
else { $args += @('--features', 'personal-background') }
Push-Location $root
try { & cargo @args; if ($LASTEXITCODE -ne 0) { throw "cargo build failed" } } finally { Pop-Location }
$exe = Join-Path $target 'release\meeeh.exe'
"{0}  {1:N0} bytes" -f $exe, (Get-Item $exe).Length
