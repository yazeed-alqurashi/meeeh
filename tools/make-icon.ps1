# Generates res/meeeh.ico: a minimal mark (pale moon over a thin dark-red horizon on black).
# No text, no third-party symbols. Every size is rendered directly (no downscaling blur).
param([string]$Out = (Join-Path $PSScriptRoot '..\res\meeeh.ico'))
Add-Type -AssemblyName System.Drawing

$sizes = 16, 20, 24, 32, 40, 48, 64, 128, 256
$pngs = foreach ($s in $sizes) {
    $bmp = New-Object System.Drawing.Bitmap $s, $s, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = 'AntiAlias'
    $g.PixelOffsetMode = 'HighQuality'
    $g.Clear([System.Drawing.Color]::FromArgb(255, 10, 10, 10))
    # moon
    $r = $s * 0.22
    $cx = $s * 0.62; $cy = $s * 0.38
    $moon = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 236, 236, 236))
    $g.FillEllipse($moon, [single]($cx - $r), [single]($cy - $r), [single](2 * $r), [single](2 * $r))
    # horizon
    $h = [Math]::Max(1.0, $s * 0.045)
    $red = New-Object System.Drawing.SolidBrush ([System.Drawing.Color]::FromArgb(255, 150, 24, 30))
    $g.FillRectangle($red, [single]($s * 0.16), [single]($s * 0.74), [single]($s * 0.68), [single]$h)
    $g.Dispose()
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    , $ms.ToArray()
}

$fs = [System.IO.File]::Create($Out)
$bw = New-Object System.IO.BinaryWriter $fs
$bw.Write([UInt16]0); $bw.Write([UInt16]1); $bw.Write([UInt16]$sizes.Count)
$offset = 6 + 16 * $sizes.Count
for ($i = 0; $i -lt $sizes.Count; $i++) {
    $s = $sizes[$i]; $d = $pngs[$i]
    $dim = if ($s -ge 256) { 0 } else { $s }
    $bw.Write([byte]$dim); $bw.Write([byte]$dim); $bw.Write([byte]0); $bw.Write([byte]0)
    $bw.Write([UInt16]1); $bw.Write([UInt16]32)
    $bw.Write([UInt32]$d.Length); $bw.Write([UInt32]$offset)
    $offset += $d.Length
}
foreach ($d in $pngs) { $bw.Write($d) }
$bw.Close()
"wrote $Out ($((Get-Item $Out).Length) bytes)"
