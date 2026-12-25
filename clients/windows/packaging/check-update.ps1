<#
.SYNOPSIS
  Update the installed Windolive for real, then watch a bad update go back.

.DESCRIPTION
  For a throwaway Windows machine (the update CI job), run as administrator.
  Publishing a release proves nothing about installed copies; this drives
  the installed app the way a person does, against a signed feed on this
  machine (tests/fake_github.py, a throwaway key), with real installers:

  1. Installs the old MSI. The installed brain carries the update key.
  2. Starts the app; "Check for updates now" downloads the newer release,
     checks its signature and SHA-256, and fetches the old version's own
     signed MSI to go back to. The app says the update is ready.
  3. "Update now": the app quits, the updater installs the newer MSI and
     starts it, the new app reports its version works. Apps and features
     shows the new version.
  4. A newer release that never says it works (its package holds an app
     that reports another version): after "Update now" the updater waits,
     gives up, installs the previous MSI again on its own, and starts it.
     That version is never offered again.
  Both msiexec logs and the updater's log are printed when a step fails.

.EXAMPLE
  pwsh clients/windows/packaging/check-update.ps1 -OldMsi old.msi -OldVersion 0.9.3 -NewMsi new.msi -NewVersion 0.9.4
#>
param(
  [Parameter(Mandatory = $true)] [string] $OldMsi,
  [Parameter(Mandatory = $true)] [string] $OldVersion,
  [Parameter(Mandatory = $true)] [string] $NewMsi,
  [Parameter(Mandatory = $true)] [string] $NewVersion,
  # A full Python with `cryptography` for the signed feed.
  [string] $Python = "python"
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$OldMsi = (Resolve-Path -LiteralPath $OldMsi).Path
$NewMsi = (Resolve-Path -LiteralPath $NewMsi).Path
$Parts = $NewVersion.Split(".")
# Newer than both, so the updater offers it; its package is the OLD MSI,
# whose app reports $OldVersion: it never says "$BadVersion works".
$BadVersion = "$($Parts[0]).$($Parts[1]).$([int]$Parts[2] + 1)"

$Root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot "..\..\..")).Path
$Work = Join-Path ([IO.Path]::GetTempPath()) "windolive-check-update"
$Feed = Join-Path $Work "feed"
$FakeGitHub = Join-Path $Root "tests\fake_github.py"
$InstallDir = Join-Path $env:ProgramFiles "Windolive"
$AppExe = Join-Path $InstallDir "bin\windolive-app.exe"
$Updates = Join-Path $env:LOCALAPPDATA "Windolive\updates"
$AppLog = Join-Path $env:LOCALAPPDATA "Windolive\app.log"
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)

Add-Type -Namespace Wu -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetWindowTextW(IntPtr h, System.Text.StringBuilder s, int n);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
'@
$ID_UPDATE = 17        # "Update now to ..." in the icon's menu
$ID_CHECK_UPDATE = 18  # "Check for updates now"

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "Windolive" })
}

function Get-InstalledVersion {
  $e = @(Get-AppsEntry)
  if ($e.Count -ne 1) { return "($($e.Count) entries)" }
  $e[0].DisplayVersion
}

# A file the app or the updater may hold open for writing.
function Read-Shared([string] $Path) {
  if (-not (Test-Path -LiteralPath $Path)) { return "" }
  $f = [IO.File]::Open($Path, 'Open', 'Read', 'ReadWrite')
  try { (New-Object IO.StreamReader($f)).ReadToEnd() } finally { $f.Dispose() }
}

function Show-Logs {
  foreach ($p in @($AppLog, (Join-Path $Updates "update.log"))) {
    Write-Host "---- $p (last 80 lines) ----"
    ((Read-Shared $p) -split "`r?`n" | Select-Object -Last 80) | ForEach-Object { Write-Host $_ }
  }
  Get-ChildItem -LiteralPath $Updates -Filter "msiexec-*.log" -ErrorAction SilentlyContinue | ForEach-Object {
    Write-Host "---- $($_.FullName) (errors) ----"
    (Get-Content -LiteralPath $_.FullName | Select-String -Pattern "error|Return value 3|MainEngineThread" | Select-Object -Last 20) |
      ForEach-Object { Write-Host $_.Line }
  }
  Write-Host "---- end of logs ----"
}

function Wait-Until([scriptblock] $Done, [int] $Seconds, [string] $What) {
  $deadline = (Get-Date).AddSeconds($Seconds)
  while ((Get-Date) -lt $deadline) {
    if (& $Done) { return }
    Start-Sleep -Seconds 2
  }
  Show-Logs
  throw "timed out after $Seconds s waiting for: $What"
}

function Count-Matches([string] $Text, [string] $Pattern) { ([regex]::Matches($Text, $Pattern)).Count }

# The running app's hidden main window, whose title names its version.
function Get-MainTitle {
  $h = [Wu.U]::FindWindowW("WindoliveMain", [NullString]::Value)
  if ($h -eq [IntPtr]::Zero) { return "" }
  $sb = New-Object System.Text.StringBuilder 64
  [void][Wu.U]::GetWindowTextW($h, $sb, 64)
  $sb.ToString()
}

# A pick from the icon's menu, as Windows delivers it (WM_COMMAND).
function Send-MenuCommand([int] $Id) {
  $h = [Wu.U]::FindWindowW("WindoliveMain", [NullString]::Value)
  if ($h -eq [IntPtr]::Zero) { Show-Logs; throw "no running Windolive to send menu item $Id to" }
  if (-not [Wu.U]::PostMessageW($h, 0x0111, [IntPtr]$Id, [IntPtr]::Zero)) { throw "PostMessage failed" }
}

function Invoke-Msiexec([string[]] $Arguments) {
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  if ($p.ExitCode -notin @(0, 3010, 1641)) { throw "msiexec $($Arguments -join ' ') exited with $($p.ExitCode)" }
}

function Stop-Windolive {
  Get-Process -Name "windolive-app", "windolive-updater" -ErrorAction SilentlyContinue | Stop-Process -Force
  Get-Process -Name python -ErrorAction SilentlyContinue | Where-Object { $_.Path -like "$InstallDir*" } | Stop-Process -Force
}

if (Get-AppsEntry) { throw "Windolive is already installed on this machine; this check needs a clean one" }
if (Test-Path -LiteralPath $Work) { Remove-Item -LiteralPath $Work -Recurse -Force }
New-Item -ItemType Directory -Force -Path $Feed | Out-Null
Remove-Item -LiteralPath $Updates -Recurse -Force -ErrorAction SilentlyContinue
Remove-Item -LiteralPath $AppLog -Force -ErrorAction SilentlyContinue

Write-Host "feed: a signed GitHub on 127.0.0.1 with $OldVersion and $NewVersion"
$Key = Join-Path $Work "key.b64"
$Keys = Join-Path $Work "keys.json"
$PortFile = Join-Path $Work "port"
$env:PYTHONPATH = Join-Path $Root "src"  # fake_github names the feed repo from windolive.update
& $Python -B $FakeGitHub keygen --private $Key --public $Keys
if ($LASTEXITCODE -ne 0) { throw "keygen failed" }
foreach ($r in @(@($OldVersion, $OldMsi), @($NewVersion, $NewMsi))) {
  & $Python -B $FakeGitHub release --dir $Feed --version $r[0] --asset "windows-x64=$($r[1])" --key $Key | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "could not add release $($r[0]) to the feed" }
}
$Server = Start-Process -FilePath $Python -PassThru -WindowStyle Hidden `
  -ArgumentList @("-B", "`"$FakeGitHub`"", "serve", "--dir", "`"$Feed`"", "--port-file", "`"$PortFile`"")
Wait-Until { Test-Path -LiteralPath $PortFile } 30 "the feed to listen"
$Port = (Get-Content -LiteralPath $PortFile -Raw).Trim()
Remove-Item -LiteralPath env:PYTHONPATH

try {
  Write-Host "1. install $OldVersion"
  Invoke-Msiexec @("/i", "`"$OldMsi`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Work 'install-old.log')`"")
  if ((Get-InstalledVersion) -ne $OldVersion) { throw "Apps and features shows $(Get-InstalledVersion), expected $OldVersion" }
  # A desktop shortcut the person deletes stays deleted through updates.
  $DesktopLink = Join-Path $env:PUBLIC "Desktop\Windolive.lnk"
  if (-not (Test-Path -LiteralPath $DesktopLink)) { throw "no desktop shortcut at $DesktopLink" }
  Remove-Item -LiteralPath $DesktopLink
  # The real public key ships in the installed brain (no key: no updates, ever).
  $Brain = Join-Path $InstallDir "brain\python\python.exe"
  & $Brain -I -B -c "from windolive import update; k = update.load_keys(); assert k, 'no update key'; print('installed brain: update keys', len(k))"
  if ($LASTEXITCODE -ne 0) { throw "the installed brain has no update key" }

  # The app (and the updater and every app it starts) reads the feed from
  # these; the brain honours them only for a 127.0.0.1 address.
  $env:WINDOLIVE_UPDATE_TEST_FEED = "http://127.0.0.1:$Port"
  $env:WINDOLIVE_UPDATE_TEST_KEYS = $Keys
  Start-Process -FilePath $AppExe | Out-Null
  Wait-Until { (Get-MainTitle) -eq "Windolive $OldVersion" -and (Read-Shared $AppLog) -match "ready: hotkey" } 120 "the $OldVersion app to start"

  Write-Host "2. Check for updates now"
  Send-MenuCommand $ID_CHECK_UPDATE
  $Ready = "update: $([regex]::Escape($NewVersion)) downloaded and verified, with the rollback copy"
  Wait-Until { (Read-Shared $AppLog) -match $Ready } 900 "$NewVersion downloaded and verified"
  $Log = Read-Shared $AppLog
  if ($Log -notmatch "bar: Windolive $([regex]::Escape($NewVersion)) is ready") { Show-Logs; throw "the app did not say the update is ready" }
  # Asked again: the verified files already there are kept (same answer, no new download).
  Send-MenuCommand $ID_CHECK_UPDATE
  Wait-Until { (Count-Matches (Read-Shared $AppLog) $Ready) -ge 2 } 300 "the second check"

  Write-Host "3. Update now: $OldVersion -> $NewVersion"
  Send-MenuCommand $ID_UPDATE
  $UpdateLog = Join-Path $Updates "update.log"
  Wait-Until { (Read-Shared $UpdateLog) -match "Updated to Windolive $([regex]::Escape($NewVersion))\." } 600 "the update to $NewVersion"
  if ((Get-InstalledVersion) -ne $NewVersion) { Show-Logs; throw "Apps and features shows $(Get-InstalledVersion), expected $NewVersion" }
  Wait-Until { (Get-MainTitle) -eq "Windolive $NewVersion" } 60 "the $NewVersion app to run"
  if (Test-Path -LiteralPath $DesktopLink) { throw "the update brought back the desktop shortcut the person deleted" }
  Write-Host "   updated: Apps and features shows $NewVersion and the $NewVersion app runs"

  Write-Host "4. $BadVersion never says it works: the updater must go back to $NewVersion"
  $env:PYTHONPATH = Join-Path $Root "src"
  & $Python -B $FakeGitHub release --dir $Feed --version $BadVersion --asset "windows-x64=$OldMsi" --key $Key | Out-Null
  if ($LASTEXITCODE -ne 0) { throw "could not add release $BadVersion to the feed" }
  Remove-Item -LiteralPath env:PYTHONPATH
  Send-MenuCommand $ID_CHECK_UPDATE
  Wait-Until { (Read-Shared $AppLog) -match "update: $([regex]::Escape($BadVersion)) downloaded and verified" } 900 "$BadVersion downloaded"
  Send-MenuCommand $ID_UPDATE
  $Back = "Windolive $([regex]::Escape($BadVersion)) did not start, so it went back to $([regex]::Escape($NewVersion)) on its own"
  Wait-Until { (Read-Shared $UpdateLog) -match $Back } 900 "the rollback to $NewVersion"
  if ((Get-InstalledVersion) -ne $NewVersion) { Show-Logs; throw "after the rollback Apps and features shows $(Get-InstalledVersion), expected $NewVersion" }
  Wait-Until { (Get-MainTitle) -eq "Windolive $NewVersion" } 60 "the $NewVersion app to run again"
  $Skip = Read-Shared (Join-Path $Updates "skip")
  if ($Skip -notmatch "(?m)^$([regex]::Escape($BadVersion))$") { throw "$BadVersion is not on the skip list: '$Skip'" }
  Write-Host "   went back: Apps and features shows $NewVersion, $BadVersion is skipped"

  Write-Host "5. $BadVersion is not offered again"
  Send-MenuCommand $ID_CHECK_UPDATE
  Wait-Until { (Read-Shared $AppLog) -match "update: $([regex]::Escape($BadVersion)) did not start here before, so it is not offered" } 300 "$BadVersion to be skipped"
  $Ups = Read-Shared $UpdateLog
  if ((Count-Matches $Ups "msiexec update:") -ne 2 -or (Count-Matches $Ups "msiexec rollback:") -ne 1) { Show-Logs; throw "unexpected installs:`n$Ups" }
  Write-Host "update check: PASS"
} finally {
  Remove-Item -LiteralPath env:WINDOLIVE_UPDATE_TEST_FEED, env:WINDOLIVE_UPDATE_TEST_KEYS -ErrorAction SilentlyContinue
  Stop-Windolive
  if ($Server -and -not $Server.HasExited) { Stop-Process -Id $Server.Id -Force -ErrorAction SilentlyContinue }
  if (Get-AppsEntry) {
    $code = (Get-AppsEntry)[0].PSChildName
    Start-Process -FilePath "msiexec.exe" -ArgumentList @("/x", $code, "/qn", "/norestart") -Wait | Out-Null
  }
}
