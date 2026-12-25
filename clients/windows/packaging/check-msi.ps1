<#
.SYNOPSIS
  Install the built Windolive MSI, check what a user sees, then remove it.

.DESCRIPTION
  For a throwaway Windows machine (the msi CI job), run as administrator. It
  installs the MSI silently and checks:
  - Apps and features lists Windolive (an uninstall entry named Windolive, with
    its version and the uninstall command);
  - the Start menu entry "Windolive" points at bin\windolive-app.exe, with an icon,
    and the app starts (no console) and stays up;
  - the installed files are there, and the installed brain imports, with the
    parts of pywin32 that mcp uses;
  - bin\ is on the machine PATH, and windolive-brain.cmd and windolive-windows.exe
    found by name there are the installed ones;
  - removing it takes away the entry, both shortcuts, the folder and the PATH
    entry;
  - installed by hand, through the installer's own pages, the app opens when
    the last page closes.
  Both msiexec logs are written next to the MSI.

.EXAMPLE
  pwsh clients/windows/packaging/check-msi.ps1 -Msi clients/windows/packaging/out/Windolive-0.9.20-x64.msi
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  # Default: the version in the file name build-msi.ps1 gives it.
  [string] $Version = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$Msi = (Resolve-Path -LiteralPath $Msi).Path
if (-not $Version) {
  if ((Split-Path -Leaf $Msi) -notmatch '^Windolive-(\d+\.\d+\.\d+)-x64\.msi$') { throw "pass -Version: no version in the file name $Msi" }
  $Version = $Matches[1]
}
$Logs = Split-Path -Parent $Msi
$InstallDir = Join-Path $env:ProgramFiles "Windolive"
$Shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\Windolive.lnk"
$DesktopLink = Join-Path $env:PUBLIC "Desktop\Windolive.lnk"
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "Windolive" })
}

function Invoke-Msiexec([string[]] $Arguments) {
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  # 3010: done, a restart is needed to finish; 1641: done, a restart was started.
  if ($p.ExitCode -notin @(0, 3010, 1641)) { throw "msiexec $($Arguments -join ' ') exited with $($p.ExitCode)" }
}

if (Get-AppsEntry) { throw "Windolive is already installed on this machine; this check needs a clean one" }

Write-Host "install"
Invoke-Msiexec @("/i", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'install.log')`"")

$Entry = @(Get-AppsEntry)
if ($Entry.Count -ne 1) { throw "Apps and features: expected one Windolive entry, found $($Entry.Count)" }
$Entry = $Entry[0]
if ($Entry.DisplayVersion -ne $Version) { throw "Apps and features: version $($Entry.DisplayVersion), expected $Version" }
if ($Entry.Publisher -ne "Windolive") { throw "Apps and features: publisher '$($Entry.Publisher)'" }
if (-not ($Entry.UninstallString -match "MsiExec\.exe")) { throw "Apps and features: no uninstall command ($($Entry.UninstallString))" }
Write-Host "Apps and features: $($Entry.DisplayName) $($Entry.DisplayVersion)"

foreach ($f in @("windolive.cmd", "windolive-brain.cmd", "bin\windolive-brain.cmd", "bin\windolive-windows.exe", "bin\windolive-app.exe", "bin\windolive-page-bridge.exe", "browser\com.windolive.page.json", "browser\extension\manifest.json", "browser\extension\background.js", "browser\extension\page.js", "brain\python\python.exe", "LICENSE.txt", "THIRD-PARTY-NOTICES.txt")) {
  if (-not (Test-Path -LiteralPath (Join-Path $InstallDir $f))) { throw "missing after install: $f" }
}

# The browser bridge: Chrome and Edge are told of one file, the file names a
# program that is there, and lets in the one extension that was installed
# beside it (its id is the SHA-256 of the key in its manifest, in a to p).
$HostFile = Join-Path $InstallDir "browser\com.windolive.page.json"
foreach ($Key in @("HKLM:\SOFTWARE\Google\Chrome\NativeMessagingHosts\com.windolive.page", "HKLM:\SOFTWARE\Microsoft\Edge\NativeMessagingHosts\com.windolive.page")) {
  $Registered = (Get-ItemProperty -LiteralPath $Key -ErrorAction Stop)."(default)"
  if ($Registered -ne $HostFile) { throw "$Key names '$Registered', expected $HostFile" }
}
$HostJson = Get-Content -LiteralPath $HostFile -Raw | ConvertFrom-Json
if ($HostJson.name -ne "com.windolive.page" -or $HostJson.type -ne "stdio") { throw "browser bridge file: name or type is wrong" }
$BridgeExe = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $HostFile) $HostJson.path))
if ($BridgeExe -ne (Join-Path $InstallDir "bin\windolive-page-bridge.exe")) { throw "browser bridge file names $BridgeExe" }
$ExtKey = (Get-Content -LiteralPath (Join-Path $InstallDir "browser\extension\manifest.json") -Raw | ConvertFrom-Json).key
$Sha = [Security.Cryptography.SHA256]::Create().ComputeHash([Convert]::FromBase64String($ExtKey))
$ExtId = -join ($Sha[0..15] | ForEach-Object { [char](97 + ($_ -shr 4)); [char](97 + ($_ -band 15)) })
if (@($HostJson.allowed_origins) -notcontains "chrome-extension://$ExtId/") { throw "browser bridge file does not let in the installed extension ($ExtId)" }
# Started by anything but that extension, or with the app not running, the
# bridge ends at once and says nothing.
$Bridge = Start-Process -FilePath $BridgeExe -ArgumentList "chrome-extension://aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa/" -PassThru -Wait
if ($Bridge.ExitCode -ne 0) { throw "the browser bridge exited with $($Bridge.ExitCode)" }
Write-Host "Browser bridge: registered for Chrome and Edge, extension $ExtId"

# What a user types in a new CMD window finds both commands on PATH (public
# #1105: windolive-brain.cmd was only in the install folder, not on PATH). A new
# terminal reads PATH from the registry; this process still has the old one.
# The installer adds bin\ to the machine PATH (System="yes"), and the
# uninstall takes it away again (public #1131).
function Get-MachinePathEntries {
  @(([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";" |
    Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
}
$BinDir = Join-Path $InstallDir "bin"
if ((Get-MachinePathEntries) -notcontains $BinDir) { throw "machine PATH is missing $BinDir" }
# cmd.exe and where.exe look in the current folder before PATH: run from one
# with no launcher in it, so only the installed copy can answer (public #1131).
Push-Location -LiteralPath $env:TEMP
$OldPath = $env:Path
$env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")
try {
  foreach ($Name in @("windolive-brain.cmd", "windolive-windows.exe")) {
    $Found = @(& where.exe $Name 2>$null)
    if ($LASTEXITCODE -ne 0 -or -not $Found) { throw "$Name is not on PATH after install" }
    $Want = Join-Path $BinDir $Name
    if ($Found[0].Trim() -ne $Want) { throw "$Name resolves to '$($Found[0])', expected '$Want'" }
    Write-Host "on PATH: $Name -> $($Found[0])"
  }
  # By name, through the bin\ launcher, to the brain: it answers --help.
  $Help = & cmd.exe /d /c "windolive-brain.cmd --help" | Out-String
  if ($LASTEXITCODE -ne 0 -or $Help -notmatch "usage") { throw "windolive-brain.cmd --help by name failed: $Help" }
  Write-Host "windolive-brain.cmd by name: starts the brain"
} finally {
  $env:Path = $OldPath
  Pop-Location
}
# The launchers keep CRLF line ends (cmd can miss a goto label in LF-only files).
$Launcher = [IO.File]::ReadAllText((Join-Path $InstallDir "windolive.cmd"))
if ($Launcher -match "[^\r]`n") { throw "windolive.cmd was installed with LF-only line ends" }

if (-not (Test-Path -LiteralPath $Shortcut)) { throw "no Start menu entry at $Shortcut" }
$Link = (New-Object -ComObject WScript.Shell).CreateShortcut($Shortcut)
$Want = Join-Path $InstallDir "bin\windolive-app.exe"
if ($Link.TargetPath -ne $Want) { throw "the Start menu entry points at '$($Link.TargetPath)', expected '$Want'" }
if (-not $Link.IconLocation -or $Link.IconLocation -like ",*") { throw "the Start menu entry has no icon" }
Write-Host "Start menu: Windolive -> $($Link.TargetPath) (icon $($Link.IconLocation))"
if (-not (Test-Path -LiteralPath $DesktopLink)) { throw "no desktop shortcut at $DesktopLink" }
$OnDesktop = (New-Object -ComObject WScript.Shell).CreateShortcut($DesktopLink)
if ($OnDesktop.TargetPath -ne $Want) { throw "the desktop shortcut points at '$($OnDesktop.TargetPath)', expected '$Want'" }
Write-Host "desktop: Windolive -> $($OnDesktop.TargetPath)"

# A first start as a new user would see it (first-start.ps1).
. (Join-Path $PSScriptRoot "first-start.ps1")
Test-FirstStart -Exe $Want -BrainDir $InstallDir `
  -AppLog (Join-Path $env:LOCALAPPDATA "Windolive\app.log") `
  -Keys (Join-Path $env:APPDATA "Windolive\keys.bin") `
  -Start {
    $env:WINDOLIVE_APP_TRACE = "1"
    Start-Process -FilePath $Want
    $env:WINDOLIVE_APP_TRACE = $null
  } | Out-Null

$Python = Join-Path $InstallDir "brain\python\python.exe"
& $Python -I -B -c "import windolive.cli, pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('installed brain imports')"
if ($LASTEXITCODE -ne 0) { throw "the installed brain does not import" }
# Voice for any key: no speech model ships (the MSI stays small); the app
# downloads it on demand. The installed brain says so, then loads the model
# build-msi.ps1 downloaded and transcribes with it.
if (Test-Path -LiteralPath (Join-Path $InstallDir "brain\models")) { throw "a speech model was installed with the MSI" }
$env:WINDOLIVE_MODELS_DIR = Join-Path $PSScriptRoot "out\speech-check-empty"
$Fresh = & $Python -I -B -m windolive.cli speech-model status whisper:small
Write-Host "a new PC: $Fresh"
if ("$Fresh" -match "whisper:small ready") { throw "a new PC should have to download the speech model: $Fresh" }
$Cached = Join-Path $PSScriptRoot "out\speech-check"
if (-not (Test-Path -LiteralPath $Cached)) { $Cached = Join-Path $env:TEMP "windolive-speech-check" }
$env:WINDOLIVE_MODELS_DIR = $Cached
& $Python -I -B -m windolive.cli speech-model install whisper:small | Out-Null
& $Python -I -B -c "from windolive.audio import local_speech as l; assert l.installed('whisper:small'); m = l.Model('whisper:small'); print('installed speech ok:', repr(m.transcribe(bytes(32000), 16000)), l.model_dir('whisper:small'))"
$SpeechOk = $LASTEXITCODE
Remove-Item -LiteralPath env:WINDOLIVE_MODELS_DIR -ErrorAction SilentlyContinue
if ($SpeechOk -ne 0) { throw "the installed on-device speech does not work" }

Write-Host "uninstall"
Invoke-Msiexec @("/x", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'uninstall.log')`"")
if (Get-AppsEntry) { throw "Apps and features still lists Windolive after uninstall" }
if (Test-Path -LiteralPath $Shortcut) { throw "the Start menu entry is still there after uninstall" }
if (Test-Path -LiteralPath $DesktopLink) { throw "the desktop shortcut is still there after uninstall" }
if (Test-Path -LiteralPath $InstallDir) { throw "$InstallDir is still there after uninstall" }
if ((Get-MachinePathEntries) -contains $BinDir) { throw "machine PATH still has $BinDir after uninstall" }
foreach ($Key in @("HKLM:\SOFTWARE\Google\Chrome\NativeMessagingHosts\com.windolive.page", "HKLM:\SOFTWARE\Microsoft\Edge\NativeMessagingHosts\com.windolive.page")) {
  if (Test-Path -LiteralPath $Key) { throw "$Key is still there after uninstall" }
}

# As a person installs it: the installer's own pages, pressed one by one. The
# last page opens the app.
Write-Host "install by hand"
Add-Type -AssemblyName UIAutomationClient, UIAutomationTypes
$Pages = Start-Process -FilePath "msiexec.exe" -ArgumentList @("/i", "`"$Msi`"", "/l*v", "`"$(Join-Path $Logs 'install-by-hand.log')`"") -PassThru
# The control with this name (its & access key left out) in an installer page.
function Find-OnPage([string] $Name) {
  $Root = [Windows.Automation.AutomationElement]::RootElement
  $IsPage = New-Object Windows.Automation.PropertyCondition ([Windows.Automation.AutomationElement]::ClassNameProperty), "MsiDialogCloseClass"
  foreach ($Page in $Root.FindAll([Windows.Automation.TreeScope]::Children, $IsPage)) {
    foreach ($E in $Page.FindAll([Windows.Automation.TreeScope]::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
      if (($E.Current.Name -replace "&", "") -like $Name -and $E.Current.IsEnabled -and -not $E.Current.IsOffscreen) { return $E }
    }
  }
}
function Wait-OnPage([string] $Name, [int] $Seconds) {
  $Until = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $Until) {
    $E = Find-OnPage $Name
    if ($E) { return $E }
    Start-Sleep -Milliseconds 300
  }
  throw "the installer never showed '$Name'"
}
try {
  (Wait-OnPage "I accept the terms*" 60).GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern).Toggle()
  (Wait-OnPage "Install" 20).GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
  $Finish = Wait-OnPage "Finish" 600
  $Box = (Wait-OnPage "Open Windolive now" 10).GetCurrentPattern([Windows.Automation.TogglePattern]::Pattern)
  if ($Box.Current.ToggleState -ne [Windows.Automation.ToggleState]::On) { throw "'Open Windolive now' is not ticked" }
  if (Get-Process -Name "windolive-app" -ErrorAction SilentlyContinue) { throw "the app opened before the last page closed" }
  $Finish.GetCurrentPattern([Windows.Automation.InvokePattern]::Pattern).Invoke()
  $Until = (Get-Date).AddSeconds(30)
  do {
    Start-Sleep -Milliseconds 300
    $Opened = Get-Process -Name "windolive-app" -ErrorAction SilentlyContinue
  } while (-not $Opened -and (Get-Date) -lt $Until)
  if (-not $Opened) { throw "the app did not open when the installer closed" }
  if ($Opened[0].Path -ne $Want) { throw "the installer opened $($Opened[0].Path), expected $Want" }
  Write-Host "installed by hand: the app opened when the last page closed"
} finally {
  # Only what this check started.
  Get-Process -Name "windolive-app" -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Want } | Stop-Process -Force
  Get-Process -Name "python" -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$InstallDir*" } | Stop-Process -Force
  if (-not $Pages.HasExited) { $Pages | Stop-Process -Force -ErrorAction SilentlyContinue }
}
Invoke-Msiexec @("/x", "`"$Msi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs 'uninstall-by-hand.log')`"")
Write-Host "install check: PASS"
