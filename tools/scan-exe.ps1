# Privacy check: verifies meeeh.exe contains none of this PC's account identifiers.
# Collects Steam login names, persona names and SteamIDs, Battle.net emails, meeeh's own account
# names and the Windows user/computer names, then searches the EXE for each (ASCII and UTF-16).
# Prints counts only - never the identifiers themselves.
param([string]$Exe = (Join-Path $PSScriptRoot '..\target\release\meeeh.exe'), [switch]$Explain)
$ids = New-Object System.Collections.Generic.HashSet[string]
function Add-Id($s) { if ($s -and $s.Trim().Length -ge 4) { [void]$ids.Add($s.Trim()) } }

$steam = (Get-ItemProperty 'HKCU:\Software\Valve\Steam' -ErrorAction SilentlyContinue).SteamPath
if ($steam) {
    $lu = Join-Path ($steam -replace '/', '\') 'config\loginusers.vdf'
    if (Test-Path $lu) {
        foreach ($m in [regex]::Matches((Get-Content $lu -Raw), '"(\d{17})"|"(?:AccountName|PersonaName)"\s+"([^"]*)"')) {
            Add-Id $m.Groups[1].Value; Add-Id $m.Groups[2].Value
        }
    }
}
$bn = Join-Path $env:APPDATA 'Battle.net\Battle.net.config'
if (Test-Path $bn) {
    $saved = ((Get-Content $bn -Raw | ConvertFrom-Json).Client.SavedAccountNames)
    if ($saved) { $saved -split ',' | ForEach-Object { Add-Id $_ } }
}
$data = Join-Path $env:LOCALAPPDATA 'meeeh\data.json'
if (Test-Path $data) {
    $d = Get-Content $data -Raw | ConvertFrom-Json
    foreach ($p in 'steam', 'battlenet', 'riot') {
        foreach ($a in $d.$p.accounts) { Add-Id $a.id; Add-Id $a.login; Add-Id $a.auto_name; Add-Id $a.custom_name }
    }
}
Add-Id $env:USERNAME; Add-Id $env:COMPUTERNAME; Add-Id $env:USERPROFILE

$bytes = [IO.File]::ReadAllBytes((Resolve-Path $Exe))
$ascii = [Text.Encoding]::GetEncoding(28591).GetString($bytes).ToLowerInvariant()
$utf16 = [Text.Encoding]::Unicode.GetString($bytes).ToLowerInvariant()
$utf16b = [Text.Encoding]::Unicode.GetString($bytes, 1, $bytes.Length - 1).ToLowerInvariant()
$hits = 0
foreach ($id in $ids) {
    $l = $id.ToLowerInvariant()
    foreach ($pair in @(@('ascii', $ascii), @('utf16', $utf16), @('utf16b', $utf16b))) {
        # Whole tokens only: a short name inside an ordinary word (e.g. in the GPL text) is not a leak.
        $m = [regex]::Match($pair[1], '(?<![a-z0-9])' + [regex]::Escape($l) + '(?![a-z0-9])')
        if (-not $m.Success) { continue }
        $i = $m.Index
        $hits++
        if ($Explain) {
            # The identifier itself is masked; only surrounding EXE bytes are shown.
            $pre = $pair[1].Substring([Math]::Max(0, $i - 30), [Math]::Min(30, $i))
            $post = $pair[1].Substring($i + $l.Length, [Math]::Min(30, $pair[1].Length - $i - $l.Length))
            $kind = if ($l -match '@') { 'email' } elseif ($l -match '^\d+$') { 'digits' } else { 'text' }
            ("  match ({0}, {1} chars, {2}): {3}<masked>{4}" -f $kind, $l.Length, $pair[0], $pre, $post) -replace '[^\x20-\x7e]', '.'
        }
        break
    }
}
"Identifiers checked: $($ids.Count); found in the EXE: $hits"
if ($hits -gt 0) { exit 1 }
