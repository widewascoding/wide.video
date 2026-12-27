param(
    [string]$KdenliveRoot = 'C:\Program Files\Kdenlive',
    [string]$OutputCsv = (Join-Path $PSScriptRoot '..\..\docs\parity-ledger.csv'),
    [string]$OutputSummary = (Join-Path $PSScriptRoot '..\..\docs\parity-summary.md')
)

$ErrorActionPreference = 'Stop'

function Get-ChildText {
    param([System.Xml.XmlNode]$Node, [string]$LocalName)
    $found = $Node.SelectSingleNode("*[local-name()='$LocalName']")
    if ($found) { return $found.InnerText.Trim() }
    return ''
}

function Read-XmlSafe {
    param([string]$Path)
    $doc = New-Object System.Xml.XmlDocument
    $doc.XmlResolver = $null
    $doc.Load($Path)
    return $doc
}

function Add-Row {
    param(
        [System.Collections.Generic.List[object]]$Rows,
        [string]$Area,
        [string]$Id,
        [string]$Name,
        [string]$Detail
    )
    $Rows.Add([pscustomobject]@{
        area   = $Area
        id     = $Id
        name   = $Name
        detail = $Detail
        priority = 'unranked'
        status = 'missing'
        owner  = ''
        test   = ''
        notes  = ''
    })
}

$data = Join-Path $KdenliveRoot 'bin\data\kdenlive'
$mlt = Join-Path $KdenliveRoot 'share\mlt'
if (-not (Test-Path $data)) {
    throw "Kdenlive data directory not found: $data"
}

$rows = New-Object 'System.Collections.Generic.List[object]'

# Effects
$effectsDir = Join-Path $data 'effects'
foreach ($file in Get-ChildItem $effectsDir -Recurse -File -Filter '*.xml' | Sort-Object FullName) {
    $rel = $file.FullName.Substring($effectsDir.Length + 1) -replace '\\', '/'
    $id = $rel -replace '\.xml$', ''
    try {
        $doc = Read-XmlSafe $file.FullName
        $root = $doc.DocumentElement
        $tag = $root.GetAttribute('tag')
        $type = $root.GetAttribute('type')
        $name = Get-ChildText $root 'name'
        if (-not $tag) { $tag = '' }
        Add-Row $rows 'effect' $id $name "tag=$tag;type=$type;file=$rel"
    } catch {
        Add-Row $rows 'effect' $id '' "file=$rel;parse_error=$($_.Exception.Message)"
    }
}

# Transitions
$transitionsDir = Join-Path $data 'transitions'
foreach ($file in Get-ChildItem $transitionsDir -File -Filter '*.xml' | Sort-Object Name) {
    $id = $file.BaseName
    try {
        $doc = Read-XmlSafe $file.FullName
        $root = $doc.DocumentElement
        $tag = $root.GetAttribute('tag')
        if (-not $tag) { $tag = $id }
        $name = Get-ChildText $root 'name'
        Add-Row $rows 'transition' $tag $name "file=$($file.Name)"
    } catch {
        Add-Row $rows 'transition' $id '' "file=$($file.Name);parse_error=$($_.Exception.Message)"
    }
}

# Generators
$generatorsDir = Join-Path $data 'generators'
foreach ($file in Get-ChildItem $generatorsDir -File -Filter '*.xml' | Sort-Object Name) {
    $id = $file.BaseName
    try {
        $doc = Read-XmlSafe $file.FullName
        $root = $doc.DocumentElement
        $tag = $root.GetAttribute('tag')
        if (-not $tag) { $tag = $id }
        $name = Get-ChildText $root 'name'
        Add-Row $rows 'generator' $tag $name "file=$($file.Name)"
    } catch {
        Add-Row $rows 'generator' $id '' "file=$($file.Name);parse_error=$($_.Exception.Message)"
    }
}

# Kdenlive project profiles
$profilesDir = Join-Path $data 'profiles'
foreach ($file in Get-ChildItem $profilesDir -File | Sort-Object Name) {
    $description = ''
    $lines = Get-Content $file.FullName -ErrorAction SilentlyContinue
    foreach ($line in $lines) {
        if ($line -match '^description=(.*)$') { $description = $Matches[1]; break }
    }
    Add-Row $rows 'profile' $file.Name $description "mlt_profile=$($file.BaseName)"
}

# MLT profiles (secondary; project profiles are stored in the Kdenlive profile files)
$mltProfilesDir = Join-Path $mlt 'profiles'
if (Test-Path $mltProfilesDir) {
    foreach ($file in Get-ChildItem $mltProfilesDir -File | Sort-Object Name) {
        $description = ''
        $lines = Get-Content $file.FullName -ErrorAction SilentlyContinue
        foreach ($line in $lines) {
            if ($line -match '^description=(.*)$') { $description = $Matches[1]; break }
        }
        Add-Row $rows 'mlt_profile' $file.Name $description "source=share/mlt/profiles"
    }
}

# Render presets
$exportProfiles = Join-Path $data 'export\profiles.xml'
if (Test-Path $exportProfiles) {
    $doc = Read-XmlSafe $exportProfiles
    foreach ($group in $doc.SelectNodes('//group')) {
        $groupId = $group.GetAttribute('id')
        $groupName = Get-ChildText $group 'name'
        foreach ($preset in $group.SelectNodes('profile')) {
            $presetName = $preset.GetAttribute('name')
            $extension = $preset.GetAttribute('extension')
            $id = "$groupId/$presetName"
            Add-Row $rows 'render_preset' $id $presetName "group=$groupName;extension=$extension"
        }
    }
}

# Layouts
$layoutsDir = Join-Path $data 'layouts'
foreach ($file in Get-ChildItem $layoutsDir -File -Filter '*.json' | Sort-Object Name) {
    $name = $file.BaseName
    try {
        $json = Get-Content $file.FullName -Raw | ConvertFrom-Json
        if ($json.kdenliveInfo -and $json.kdenliveInfo.Count -gt 0 -and $json.kdenliveInfo[0].displayName) {
            $name = $json.kdenliveInfo[0].displayName
        }
    } catch { }
    Add-Row $rows 'layout' $file.BaseName $name "file=$($file.Name)"
}

# Shortcut schemes
$shortcutsDir = Join-Path $data 'shortcuts'
if (Test-Path $shortcutsDir) {
    foreach ($file in Get-ChildItem $shortcutsDir -File | Sort-Object Name) {
        Add-Row $rows 'shortcut_scheme' $file.BaseName $file.Name "file=$($file.Name)"
    }
}

# Effect templates
$templatesDir = Join-Path $data 'effect-templates'
if (Test-Path $templatesDir) {
    foreach ($file in Get-ChildItem $templatesDir -File -Filter '*.xml' | Sort-Object Name) {
        $name = $file.BaseName
        try {
            $doc = Read-XmlSafe $file.FullName
            $idAttr = $doc.DocumentElement.GetAttribute('id')
            if ($idAttr) { $name = $idAttr }
        } catch { }
        Add-Row $rows 'effect_template' $file.BaseName $name "file=$($file.Name)"
    }
}

$rows = $rows | Sort-Object area, id
$outDir = Split-Path $OutputCsv -Parent
if (-not (Test-Path $outDir)) { New-Item -ItemType Directory -Force -Path $outDir | Out-Null }
$rows | Export-Csv -Path $OutputCsv -NoTypeInformation -Encoding UTF8

$counts = $rows | Group-Object area | Sort-Object Name
$md = New-Object System.Collections.Generic.List[string]
$md.Add('# Kdenlive parity ledger summary')
$md.Add('')
$md.Add('Generated from the installed Kdenlive resources. Every row starts as `missing`;')
$md.Add('priority, owner, tests, and waivers are assigned during M0 triage.')
$md.Add('')
$md.Add("- Kdenlive root: ``$KdenliveRoot``")
$md.Add("- Generated (UTC): $(Get-Date -Format 'yyyy-MM-ddTHH:mm:ssZ')")
$md.Add("- Total entries: $($rows.Count)")
$md.Add('')
$md.Add('| Area | Entries | Missing | Pass | Waived |')
$md.Add('|---|---:|---:|---:|---:|')
foreach ($group in $counts) {
    $g = $group.Group
    $missing = @($g | Where-Object status -eq 'missing').Count
    $pass = @($g | Where-Object status -eq 'pass').Count
    $waived = @($g | Where-Object status -eq 'waived').Count
    $md.Add("| $($group.Name) | $($group.Count) | $missing | $pass | $waived |")
}
$md.Add('')
$md.Add('Full ledger: `docs/parity-ledger.csv`')
$md | Set-Content -Path $OutputSummary -Encoding UTF8

Write-Host "wrote $($rows.Count) ledger rows -> $OutputCsv"
$counts | ForEach-Object { Write-Host ("  {0,-18} {1}" -f $_.Name, $_.Count) }
