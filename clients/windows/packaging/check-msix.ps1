<#
.SYNOPSIS
  Install the built Windolive Store package (MSIX), check what a user sees,
  then remove it.

.DESCRIPTION
  For a throwaway Windows machine (the msix CI job), run as administrator.
  The Store signs the package after certification; until then Windows only
  installs a signed one, so this check signs a COPY with a certificate it
  makes for the test and trusts on this machine alone, and removes both at
  the end. The package build-msix.ps1 made is not changed.

  It checks:
  - the package installs, with the identity and version of its manifest, and
    its files are there;
  - a first start from the Start menu entry (first-start.ps1), the app
    running as the package from Windows' own apps folder;
  - the app knows it is the Store copy: its own updater stays off;
  - "Start with Windows", ticked on the first Save, is the package's startup
    task, and nothing is written to this user's Run key;
  - the packaged brain answers the app (first-start.ps1 waits for its
    planner line; the same staged files' imports are checked by check-msi.ps1);
  - removing it leaves no package.

.EXAMPLE
  pwsh clients/windows/packaging/check-msix.ps1 -Msix clients/windows/packaging/out/Windolive-1.0.0-x64.msix
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msix
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest
# The package cmdlets are Windows PowerShell's.
Import-Module Appx -UseWindowsPowerShell -WarningAction SilentlyContinue

$Msix = (Resolve-Path -LiteralPath $Msix).Path
$Temp = Join-Path ([IO.Path]::GetTempPath()) ("windolive-msix-check-" + [Guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Force -Path $Temp | Out-Null

# What the package says it is.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$Zip = [IO.Compression.ZipFile]::OpenRead($Msix)
try {
  $Names = @($Zip.Entries | ForEach-Object { $_.FullName })
  $Entry = $Zip.GetEntry("AppxManifest.xml")
  if (-not $Entry) { throw "no AppxManifest.xml in $Msix" }
  $Reader = New-Object IO.StreamReader ($Entry.Open())
  $Manifest = [xml] $Reader.ReadToEnd()
  $Reader.Dispose()
} finally {
  $Zip.Dispose()
}
$Id = $Manifest.Package.Identity
$AppId = $Manifest.Package.Applications.Application.Id
Write-Host "package: $($Id.Name) $($Id.Version), publisher $($Id.Publisher)"
if ($Id.Version -notmatch '^\d+\.\d+\.\d+\.0$') { throw "the package version $($Id.Version) must end in .0 for the Store" }
foreach ($f in @("bin/windolive-app.exe", "brain/python/python.exe", "resources.pri", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt", "Assets/StoreLogo.scale-100.png", "Assets/Square44x44Logo.targetsize-32_altform-unplated.png", "Assets/Square150x150Logo.scale-200.png")) {
  if ($Names -notcontains $f) { throw "missing in the package: $f" }
}
foreach ($Not in @($Names | Where-Object { $_ -match '^browser/|\.cmd$|windolive-page-bridge|^brain/models/' })) {
  throw "the Store package must not hold $Not"
}
$Capabilities = @($Manifest.Package.Capabilities.ChildNodes | ForEach-Object { $_.Name })
foreach ($c in @("internetClient", "runFullTrust", "microphone")) {
  if ($Capabilities -notcontains $c) { throw "the manifest does not ask for $c" }
}
# The startup task's id is the one the app asks Windows for.
$TaskId = $Manifest.Package.Applications.Application.Extensions.Extension.StartupTask.TaskId
$InApp = Get-Content -LiteralPath (Join-Path $PSScriptRoot "..\src\win\package.rs") -Raw
if ($InApp -notmatch [regex]::Escape("STARTUP_TASK: &str = `"$TaskId`"")) { throw "the manifest's startup task '$TaskId' is not the one in src\win\package.rs" }

if (Get-AppxPackage -Name $Id.Name) { throw "$($Id.Name) is already installed on this machine; this check needs a clean one" }

$Kits = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\bin"
$SignTool = @(Get-ChildItem -LiteralPath $Kits -Directory -Filter "10.0.*" |
    Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName "x64\signtool.exe") } |
    Sort-Object { [Version] $_.Name } -Descending | ForEach-Object { Join-Path $_.FullName "x64\signtool.exe" })
if (-not $SignTool) { throw "no signtool.exe under $Kits" }

$Cert = $null
$Trusted = $null
$Family = $null
try {
  Write-Host "sign a copy for this machine"
  # Windows installs a package only when its signer's name is the manifest's
  # Publisher, letter for letter.
  $Cert = New-SelfSignedCertificate -Type Custom -Subject $Id.Publisher -KeyUsage DigitalSignature `
    -FriendlyName "Windolive package check (test only)" -CertStoreLocation "Cert:\CurrentUser\My" `
    -NotAfter (Get-Date).AddDays(2) `
    -TextExtension @("2.5.29.37={text}1.3.6.1.5.5.7.3.3", "2.5.29.19={text}")
  $Cer = Join-Path $Temp "test.cer"
  Export-Certificate -Cert $Cert -FilePath $Cer | Out-Null
  $Trusted = Import-Certificate -FilePath $Cer -CertStoreLocation "Cert:\LocalMachine\TrustedPeople"
  $Signed = Join-Path $Temp (Split-Path -Leaf $Msix)
  Copy-Item -LiteralPath $Msix -Destination $Signed
  $SignOut = @(& $SignTool[0] sign /fd SHA256 /sha1 $Cert.Thumbprint $Signed 2>&1)
  if ($LASTEXITCODE -ne 0) {
    $SignOut | Out-Host
    throw "signtool could not sign the copy"
  }

  Write-Host "install"
  Add-AppxPackage -Path $Signed
  $Package = @(Get-AppxPackage -Name $Id.Name)
  if ($Package.Count -ne 1) { throw "expected one installed $($Id.Name), found $($Package.Count)" }
  $Package = $Package[0]
  $Family = $Package.PackageFamilyName
  $InstallDir = $Package.InstallLocation
  if ("$($Package.Version)" -ne $Id.Version) { throw "installed version $($Package.Version), expected $($Id.Version)" }
  Write-Host "installed: $($Package.PackageFullName) at $InstallDir"
  $Exe = Join-Path $InstallDir "bin\windolive-app.exe"

  # Windows keeps a packaged app's new files under AppData in the package's
  # own folder.
  $Data = Join-Path $env:LOCALAPPDATA "Packages\$Family\LocalCache"
  $AppLog = Join-Path $Data "Local\Windolive\app.log"
  $Keys = Join-Path $Data "Roaming\Windolive\keys.bin"
  $RunKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
  $RunBefore = (Get-ItemProperty -LiteralPath $RunKey -ErrorAction SilentlyContinue)
  if ($RunBefore -and $RunBefore.PSObject.Properties["Windolive"]) { throw "this user's Run key already has a Windolive value; this check needs a clean machine" }

  . (Join-Path $PSScriptRoot "first-start.ps1")
  # With no microphone here the app says so; where Windows itself refuses
  # the package the microphone, it says that instead. Both are answers.
  $Started = Test-FirstStart -Exe $Exe -BrainDir $InstallDir -AppLog $AppLog -Keys $Keys `
    -TalkAnswer "bar: (No microphone|Listening|Windows is blocking the microphone)" `
    -Start { Start-Process -FilePath "shell:AppsFolder\$Family!$AppId" }
  $Started = "$Started"

  foreach ($Line in @($Started -split "`r?`n" | Where-Object { $_ -match "package: |update: |settings: start with Windows|startup task|bar: (No microphone|Listening|Windows is blocking)" })) {
    Write-Host "  app.log: $Line"
  }
  if ($Started -notmatch [regex]::Escape("package: $Family ")) { throw "the app does not know it runs as the package ${Family}:`n$Started" }
  if ($Started -notmatch "update: checks are off \(the Microsoft Store updates this copy\)") { throw "the app's own updater is not off in the Store copy:`n$Started" }
  if ($Started -notmatch "settings: start with Windows is on") { throw "Save did not turn on the package's startup task:`n$Started" }
  $RunAfter = (Get-ItemProperty -LiteralPath $RunKey -ErrorAction SilentlyContinue)
  if ($RunAfter -and $RunAfter.PSObject.Properties["Windolive"]) { throw "the Store copy wrote a Windolive value to this user's Run key" }
  Write-Host "Store copy: updater off, start with Windows is the package's startup task, no Run value"
} finally {
  Write-Host "remove"
  if ($Family) {
    Get-CimInstance -ClassName Win32_Process -Filter "Name = 'windolive-app.exe' OR Name = 'python.exe'" -ErrorAction SilentlyContinue |
      Where-Object { $_.ExecutablePath -like "*\WindowsApps\$($Id.Name)_*" } |
      ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  }
  foreach ($Installed in @(Get-AppxPackage -Name $Id.Name)) { Remove-AppxPackage -Package $Installed.PackageFullName }
  if ($Trusted) { Remove-Item -LiteralPath "Cert:\LocalMachine\TrustedPeople\$($Trusted.Thumbprint)" -Force -ErrorAction SilentlyContinue }
  if ($Cert) { Remove-Item -LiteralPath "Cert:\CurrentUser\My\$($Cert.Thumbprint)" -Force -ErrorAction SilentlyContinue }
  Remove-Item -LiteralPath $Temp -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath (Join-Path $env:USERPROFILE ".windolive\app.json") -ErrorAction SilentlyContinue
}
if (Get-AppxPackage -Name $Id.Name) { throw "$($Id.Name) is still installed after removal" }
Write-Host "package check: PASS"
