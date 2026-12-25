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

# (PowerShell turns $null into "" for a string argument: [NullString]::Value
# is the real null FindWindowW needs to match any title.)
# A first start as a new user would see it: the app starts, writes its log,
# stays up and opens the welcome tour, then Settings, by itself. The check
# then fills Settings the way a person does (picks Gemini, pastes a key,
# Save), and holds the talk
# shortcut: with no microphone on this machine the app must say so, not
# crash. A start-up failure shows a dialog and logs "cannot start".
$AppLog = Join-Path $env:LOCALAPPDATA "Windolive\app.log"
$Keys = Join-Path $env:APPDATA "Windolive\keys.bin"
Remove-Item -LiteralPath $AppLog, $Keys -ErrorAction SilentlyContinue
Remove-Item -LiteralPath (Join-Path $env:USERPROFILE ".windolive\app.json") -ErrorAction SilentlyContinue
Add-Type -Namespace Wl -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
[DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
$env:WINDOLIVE_APP_TRACE = "1"
$App = Start-Process -FilePath $Want -PassThru
$env:WINDOLIVE_APP_TRACE = $null
Start-Sleep -Seconds 8
# A first start opens the short welcome tour; skipping it (as closing it
# does) opens Settings, since there is no key yet.
$Tour = [Wl.U]::FindWindowW("WindoliveTour", [NullString]::Value)
$TourShown = $Tour -ne [IntPtr]::Zero -and [Wl.U]::IsWindowVisible($Tour)
if ($TourShown) {
  [void][Wl.U]::PostMessageW($Tour, 0x0010, [IntPtr]0, [IntPtr]0)  # WM_CLOSE
  Start-Sleep -Seconds 2
}
$Settings = [Wl.U]::FindWindowW("WindoliveSettings", [NullString]::Value)
$SettingsShown = $Settings -ne [IntPtr]::Zero -and [Wl.U]::IsWindowVisible($Settings)
$FakeKey = "check-msi-key-0123456789abcdef"
if ($SettingsShown) {
  # Google Gemini is the first company; paste a key; Save (IDOK).
  [void][Wl.U]::SendMessageW([Wl.U]::GetDlgItem($Settings, 200), 0x014E, [IntPtr]0, [IntPtr]0)  # CB_SETCURSEL
  [void][Wl.U]::SendMessageW([Wl.U]::GetDlgItem($Settings, 201), 0x000C, [IntPtr]0, "setx GEMINI_API_KEY `"$FakeKey`"")  # WM_SETTEXT
  [void][Wl.U]::SendMessageW($Settings, 0x0111, [IntPtr]1, [Wl.U]::GetDlgItem($Settings, 1))  # WM_COMMAND IDOK
  Start-Sleep -Seconds 2
  $SettingsHidden = -not [Wl.U]::IsWindowVisible($Settings)
  # The talk shortcut, as Windows reports it (WM_HOTKEY, id 1).
  $Main = [Wl.U]::FindWindowW("WindoliveMain", [NullString]::Value)
  [void][Wl.U]::PostMessageW($Main, 0x0312, [IntPtr]1, [IntPtr]0)
  # The brain starts again with the key (the first start of the bundled
  # Python is slow on a fresh machine): wait for it, reading the log the way
  # the app shares it.
  for ($i = 0; $i -lt 120; $i++) {
    Start-Sleep -Seconds 1
    if ($App.HasExited) { break }
    $f = [IO.File]::Open($AppLog, 'Open', 'Read', 'ReadWrite')
    $text = (New-Object IO.StreamReader($f)).ReadToEnd()
    $f.Dispose()
    if ($text -match "planner: gemini" -and $text -match "bar: (No microphone|Listening)") { break }
  }
}
# Starting it again from the Start menu while it runs opens its Settings
# (no dead-end "already running" box) and the second start exits.
$Second = Start-Process -FilePath $Want -PassThru
Start-Sleep -Seconds 4
$SecondExited = $Second.HasExited
$Reopened = $SettingsShown -and [Wl.U]::IsWindowVisible($Settings)

$Alive = -not $App.HasExited
Stop-Process -Id $App.Id -Force -ErrorAction SilentlyContinue
Get-Process -Name python -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$InstallDir*" } | Stop-Process -Force
# Read once the app is gone: it keeps its log open for writing.
Start-Sleep -Seconds 1
$Started = if (Test-Path -LiteralPath $AppLog) { [IO.File]::ReadAllText($AppLog) } else { "" }
if (-not $Alive -or $Started -match "panic") {
  Write-Host "---- app.log (last 60 lines) ----"
  ($Started -split "`r?`n" | Select-Object -Last 60) | ForEach-Object { Write-Host $_ }
  Write-Host "---- end of app.log ----"
}
if (-not $Alive) { throw "the app exited at start (code $($App.ExitCode)). Log:`n$Started" }
if ($Started -notmatch "Windolive app ") { throw "the app wrote no log at $AppLog" }
if ($Started -match "cannot start|panic") { throw "the app could not start:`n$Started" }
if ($Started -notmatch "ready: hotkey") { throw "the app did not finish starting:`n$Started" }
if (-not $TourShown) { throw "the welcome tour did not open on the first start:`n$Started" }
if (-not $SettingsShown) { throw "Settings did not open after the welcome tour:`n$Started" }
if (-not $SettingsHidden) { throw "Save did not close Settings:`n$Started" }
if ($Started -notmatch "a Google Gemini key was saved") { throw "Save did not keep the key:`n$Started" }
if (-not (Test-Path -LiteralPath $Keys)) { throw "no saved keys at $Keys" }
if ([IO.File]::ReadAllText($Keys) -match [regex]::Escape($FakeKey.Substring(0, 12))) { throw "the key is in clear at $Keys" }
if ($Started -match [regex]::Escape($FakeKey)) { throw "the key is in the log" }
if ($Started -notmatch "planner: gemini:gemini-4-carbon") { throw "the brain did not get the Gemini planner:`n$Started" }
if ($Started -notmatch "bar: (No microphone|Listening)") { throw "the talk shortcut did nothing:`n$Started" }
if (-not $SecondExited) { throw "a second start did not hand over to the running app" }
if (-not $Reopened) { throw "a second start did not open Settings in the running app" }
Write-Host "app: started, Settings saved an encrypted key, the talk shortcut answered, a second start opened Settings"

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
