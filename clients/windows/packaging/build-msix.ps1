<#
.SYNOPSIS
  Build the Microsoft Store package (MSIX) of Windolive from the files
  build-msi.ps1 staged.

.DESCRIPTION
  Run build-msi.ps1 first: it builds the client and the bundled brain into
  out\stage, with every check it makes. This script packs the same files as
  an MSIX for the Microsoft Store, where Microsoft signs the package after
  certification (so Windows Smart App Control lets it run, and nothing here
  signs it):

  1. The files: bin\windolive-app.exe, brain\ and the two notices. Left out,
     because a Store package cannot offer them: the command-line launchers
     and PATH entry, and the browser extension with its bridge (Chrome and
     Edge find a bridge through a machine registry key, which a package may
     not write).
  2. The package's pictures, drawn from windolive.ico in the sizes Windows
     asks for.
  3. AppxManifest.xml from store\AppxManifest.xml, with the identity of
     store\identity.json and the version, then resources.pri (the description
     in English and Arabic, and the pictures by size).
  4. makeappx pack -> out\Windolive-<version>-x64.msix.

  The identity is the app's reserved name in Partner Center (Product
  identity page). While store\identity.json is empty, the package gets a
  test identity and "test-identity" in its file name: it installs for
  testing, and the Store would refuse it.

  The Store also refuses a version that starts with 0 (and wants the fourth
  number to be 0): this script says so, and still builds the file for tests.

.EXAMPLE
  pwsh clients/windows/packaging/build-msi.ps1 -HostPython python
  pwsh clients/windows/packaging/build-msix.ps1
#>
param(
  # Default: the version in pyproject.toml (what build-msi.ps1 built).
  [ValidatePattern('^(\d+\.\d+\.\d+)?$')] [string] $Version = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Here = $PSScriptRoot
$Root = (Resolve-Path -LiteralPath (Join-Path $Here "..\..\..")).Path
$Out = Join-Path $Here "out"
$Stage = Join-Path $Out "stage"
$Store = Join-Path $Here "store"
$Work = Join-Path $Out "msix"
$Layout = Join-Path $Work "layout"
$Res = Join-Path $Work "resources"

if (-not $Version) {
  if ((Get-Content -LiteralPath (Join-Path $Root "pyproject.toml") -Raw) -notmatch '(?m)^version = "(\d+\.\d+\.\d+)"') { throw "no version in pyproject.toml" }
  $Version = $Matches[1]
}
$App = Join-Path $Stage "bin\windolive-app.exe"
if (-not (Test-Path -LiteralPath $App)) { throw "no staged app at ${App}: run build-msi.ps1 first" }
# build-msi.ps1 leaves its MSI beside the stage: the staged files are that version.
if (-not (Test-Path -LiteralPath (Join-Path $Out "Windolive-$Version-x64.msi"))) { throw "the staged files are not version ${Version}: no Windolive-$Version-x64.msi in $Out" }

# The newest Windows SDK on this machine (makeappx, makepri).
$Kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
$Sdk = @(Get-ChildItem -LiteralPath $Kits -Directory -Filter "10.0.*" -ErrorAction SilentlyContinue |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName "x64\makeappx.exe") } |
    Sort-Object { [Version] $_.Name } -Descending)
if (-not $Sdk) { throw "no Windows SDK with makeappx.exe under $Kits" }
$MakeAppx = Join-Path $Sdk[0].FullName "x64\makeappx.exe"
$MakePri = Join-Path $Sdk[0].FullName "x64\makepri.exe"
Write-Host "Windows SDK $($Sdk[0].Name)"

if (Test-Path -LiteralPath $Work) { Remove-Item -LiteralPath $Work -Recurse -Force }
New-Item -ItemType Directory -Force -Path (Join-Path $Layout "bin"), (Join-Path $Res "Assets") | Out-Null

Write-Host "1/4 files"
Copy-Item -LiteralPath $App -Destination (Join-Path $Layout "bin")
Copy-Item -LiteralPath (Join-Path $Stage "brain") -Destination $Layout -Recurse
foreach ($f in @("LICENSE.txt", "THIRD-PARTY-NOTICES.txt")) { Copy-Item -LiteralPath (Join-Path $Stage $f) -Destination $Layout }

Write-Host "2/4 pictures"
# The largest picture in windolive.ico (stored there as a PNG), drawn at each
# size Windows asks for. A tile keeps its icon in the middle with room
# around it, as Windows' own tiles do; the small icons fill their square.
Add-Type -AssemblyName System.Drawing
$Ico = [IO.File]::ReadAllBytes((Join-Path $Here "windolive.ico"))
$Best = $null
for ($i = 0; $i -lt [BitConverter]::ToUInt16($Ico, 4); $i++) {
  $At = 6 + 16 * $i
  $Entry = [pscustomobject]@{
    Width  = if ($Ico[$At] -eq 0) { 256 } else { [int] $Ico[$At] }
    Size   = [BitConverter]::ToInt32($Ico, $At + 8)
    Offset = [BitConverter]::ToInt32($Ico, $At + 12)
  }
  if (-not $Best -or $Entry.Width -gt $Best.Width) { $Best = $Entry }
}
if (-not $Best -or $Best.Width -lt 256) { throw "windolive.ico has no 256 pixel picture" }
$PngBytes = New-Object byte[] $Best.Size
[Array]::Copy($Ico, $Best.Offset, $PngBytes, 0, $Best.Size)
if ($PngBytes[0] -ne 0x89 -or $PngBytes[1] -ne 0x50) { throw "the 256 pixel picture in windolive.ico is not a PNG" }
$Source = [Drawing.Image]::FromStream((New-Object IO.MemoryStream (, $PngBytes)))
function Save-Picture([string] $Name, [int] $Side, [double] $Fill) {
  $Bitmap = New-Object Drawing.Bitmap $Side, $Side, ([Drawing.Imaging.PixelFormat]::Format32bppArgb)
  $G = [Drawing.Graphics]::FromImage($Bitmap)
  try {
    $G.Clear([Drawing.Color]::Transparent)
    $G.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $G.PixelOffsetMode = [Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $G.CompositingQuality = [Drawing.Drawing2D.CompositingQuality]::HighQuality
    $Icon = [int] [Math]::Round($Side * $Fill)
    $At = [int] (($Side - $Icon) / 2)
    $G.DrawImage($Source, $At, $At, $Icon, $Icon)
    $Bitmap.Save((Join-Path $Res "Assets\$Name"), [Drawing.Imaging.ImageFormat]::Png)
  } finally {
    $G.Dispose()
    $Bitmap.Dispose()
  }
}
foreach ($Scale in @(100, 200, 400)) {
  Save-Picture "StoreLogo.scale-$Scale.png" (50 * $Scale / 100) 1.0
  Save-Picture "Square44x44Logo.scale-$Scale.png" (44 * $Scale / 100) 1.0
  Save-Picture "Square150x150Logo.scale-$Scale.png" (150 * $Scale / 100) 0.5
}
# The taskbar, Start's list and Alt+Tab ask for these by pixel size;
# "unplated" is the icon without Windows' colored square behind it.
foreach ($Side in @(16, 24, 32, 48, 256)) {
  Save-Picture "Square44x44Logo.targetsize-$Side.png" $Side 1.0
  Save-Picture "Square44x44Logo.targetsize-${Side}_altform-unplated.png" $Side 1.0
}
$Source.Dispose()

Write-Host "3/4 manifest and resources"
$Identity = Get-Content -LiteralPath (Join-Path $Store "identity.json") -Raw | ConvertFrom-Json
foreach ($Field in @("name", "publisher", "publisher_display_name", "display_name")) {
  if (-not $Identity.PSObject.Properties[$Field] -or $Identity.$Field -isnot [string]) { throw "store\identity.json: no text value '$Field'" }
}
$Filled = @(@("name", "publisher", "publisher_display_name") | Where-Object { $Identity.$_.Trim() })
if ($Filled.Count -notin @(0, 3)) { throw "store\identity.json: fill name, publisher and publisher_display_name together (from Partner Center > Product identity), or leave all three empty" }
$TestIdentity = $Filled.Count -eq 0
if ($TestIdentity) {
  $Identity.name = "Windolive.StoreTest"
  $Identity.publisher = "CN=Windolive Store Test"
  $Identity.publisher_display_name = "Windolive (test build)"
} else {
  if ($Identity.name -notmatch '^[A-Za-z0-9.\-]{3,50}$') { throw "store\identity.json: name '$($Identity.name)' is not a package identity name" }
  if ($Identity.publisher -notmatch '^(CN|O|OU|L|S|C|E)=') { throw "store\identity.json: publisher must be the full text Partner Center shows, starting with CN=" }
}
if (-not $Identity.display_name.Trim()) { throw "store\identity.json: display_name is empty" }
$Manifest = Get-Content -LiteralPath (Join-Path $Store "AppxManifest.xml") -Raw
$Values = @{
  "@NAME@"                   = $Identity.name
  "@PUBLISHER@"              = $Identity.publisher
  "@PUBLISHER_DISPLAY_NAME@" = $Identity.publisher_display_name
  "@DISPLAY_NAME@"           = $Identity.display_name
  "@VERSION@"                = "$Version.0"
}
foreach ($Key in $Values.Keys) {
  if (-not $Manifest.Contains($Key)) { throw "store\AppxManifest.xml has no $Key" }
  $Manifest = $Manifest.Replace($Key, [Security.SecurityElement]::Escape($Values[$Key]))
}
if ($Manifest -match '@[A-Z_]+@') { throw "store\AppxManifest.xml: $($Matches[0]) was not filled" }
$ManifestPath = Join-Path $Layout "AppxManifest.xml"
[IO.File]::WriteAllText($ManifestPath, $Manifest, (New-Object Text.UTF8Encoding $false))

# resources.pri: the description by language and the pictures by size. Built
# from a folder with only those, so the brain's files are not listed in it;
# one file (the default config would split it by language and scale).
Copy-Item -LiteralPath (Join-Path $Store "Strings") -Destination $Res -Recurse
$Config = Join-Path $Work "priconfig.xml"
& $MakePri createconfig /cf $Config /dq en-US /pv 10.0.0 /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makepri createconfig failed" }
$ConfigXml = [xml] (Get-Content -LiteralPath $Config -Raw)
foreach ($Node in @($ConfigXml.SelectNodes("//packaging"))) { [void] $Node.ParentNode.RemoveChild($Node) }
$ConfigXml.Save($Config)
& $MakePri new /pr $Res /cf $Config /mn $ManifestPath /of (Join-Path $Layout "resources.pri") /o | Out-Host
if ($LASTEXITCODE -ne 0) { throw "makepri new failed" }
$Pris = @(Get-ChildItem -LiteralPath $Layout -Filter "*.pri")
if ($Pris.Count -ne 1) { throw "expected one resources.pri, found $($Pris.Name -join ', ')" }
Copy-Item -LiteralPath (Join-Path $Res "Assets") -Destination $Layout -Recurse

Write-Host "4/4 package"
$Name = if ($TestIdentity) { "Windolive-$Version-x64-test-identity.msix" } else { "Windolive-$Version-x64.msix" }
Get-ChildItem -LiteralPath $Out -Filter "Windolive-*.msix" -ErrorAction SilentlyContinue | Remove-Item -Force
$Msix = Join-Path $Out $Name
$Packed = @(& $MakeAppx pack /d $Layout /p $Msix /o 2>&1)
if ($LASTEXITCODE -ne 0) {
  $Packed | Out-Host
  throw "makeappx pack failed"
}
$Packed | Select-Object -Last 3 | Out-Host

$Hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Msix).Hash
Write-Host "built $Msix ($([Math]::Round((Get-Item -LiteralPath $Msix).Length / 1MB, 1)) MB)"
Write-Host "sha256 $Hash"
Write-Host "identity: $($Identity.name), $($Identity.publisher), version $Version.0"
if ($TestIdentity) {
  Write-Host "NOT FOR THE STORE: store\identity.json is empty, so this package has a test identity."
}
if ($Version.StartsWith("0.")) {
  Write-Host "NOT FOR THE STORE: the Store refuses a version that starts with 0 ($Version.0). It takes 1.0.0 and later."
}
