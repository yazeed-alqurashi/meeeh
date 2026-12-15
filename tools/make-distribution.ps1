# Builds the one file users download: Y:\meeeh\Distribution\meeeh.exe
#   powershell -File tools\make-distribution.ps1 -Repo owner/name
#
# The EXE is the public build (no personal artwork) with automatic updates from the GitHub releases of -Repo.
# Nothing else is needed to run it. License notices are inside the program (Settings > About > Licenses);
# the source code and license files are published on GitHub with every release, not handed to users.
param(
    [Parameter(Mandatory = $true)][ValidatePattern('^[A-Za-z0-9-]+/[A-Za-z0-9._-]+$')][string]$Repo,
    [string]$Out = (Join-Path $PSScriptRoot '..\Distribution')
)
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$env:MEEEH_UPDATE_REPO = $Repo
try { & (Join-Path $PSScriptRoot 'build-release.ps1') -Public | Out-Null } finally { Remove-Item Env:MEEEH_UPDATE_REPO }
$exe = Join-Path $root 'target\public\release\meeeh.exe'
foreach ($f in 'assets\background.png', 'res\meeeh-personal.ico') {
    $p = Join-Path $root $f
    if (-not (Test-Path $p)) { continue }
    $latin = [Text.Encoding]::GetEncoding(28591)
    $b = [IO.File]::ReadAllBytes($p); $chunk = $b[([int]($b.Length / 2))..([int]($b.Length / 2) + 255)]
    if ($latin.GetString([IO.File]::ReadAllBytes($exe)).Contains($latin.GetString($chunk))) { throw "Personal artwork ($f) found in the public build." }
}
if (-not [Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe)).Contains($Repo)) { throw "The build has no update address." }
New-Item -ItemType Directory -Force $Out | Out-Null
Get-ChildItem $Out -Force | Remove-Item -Recurse -Force
Copy-Item $exe (Join-Path $Out 'meeeh.exe')
"{0}  {1:N0} bytes  SHA-256 {2}" -f (Join-Path $Out 'meeeh.exe'), (Get-Item $exe).Length, (Get-FileHash $exe -Algorithm SHA256).Hash.ToLower()
"Updates from: https://github.com/$Repo/releases"
