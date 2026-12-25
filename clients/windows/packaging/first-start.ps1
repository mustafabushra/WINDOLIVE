<#
.SYNOPSIS
  Drive an installed Windolive through its first start, as a new user sees it.

.DESCRIPTION
  Dot-sourced by the install checks (check-msi.ps1, check-msix.ps1), which
  differ only in how the app was installed and where Windows keeps its files.
  Test-FirstStart starts the app, waits for the welcome tour, closes it (as
  skipping it does), fills Settings the way a person does (picks Gemini,
  pastes a key, Save) and holds the talk shortcut: with no microphone on the
  machine the app must say so, not crash. It then starts the app a second
  time, which must hand over to the running one and open its Settings.
  It stops the app and its brain, checks the log and the saved key, and
  returns the log's text. A start-up failure shows a dialog and logs
  "cannot start".
#>

# (PowerShell turns $null into "" for a string argument: [NullString]::Value
# is the real null FindWindowW needs to match any title.)
Add-Type -Namespace Wl -Name U -MemberDefinition @'
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
[DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
[DllImport("user32.dll")] public static extern IntPtr GetDlgItem(IntPtr h, int id);
[DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, string l);
[DllImport("user32.dll")] public static extern IntPtr SendMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
[DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
'@

function Test-FirstStart {
  param(
    # Starts the app the way this kind of install does.
    [Parameter(Mandatory = $true)] [scriptblock] $Start,
    # The installed windolive-app.exe: the running app must be this file.
    [Parameter(Mandatory = $true)] [string] $Exe,
    # The install folder: its brain (python.exe) is stopped at the end.
    [Parameter(Mandatory = $true)] [string] $BrainDir,
    # Where this install's app.log and saved keys are.
    [Parameter(Mandatory = $true)] [string] $AppLog,
    [Parameter(Mandatory = $true)] [string] $Keys,
    # What the bar says when the talk shortcut is pressed.
    [string] $TalkAnswer = "bar: (No microphone|Listening)"
  )
  # The running app, by the file it runs from. Asked of Windows' own process
  # list: Get-Process cannot read the path of a Store package's process.
  function Get-App {
    @(Get-CimInstance -ClassName Win32_Process -Filter "Name = 'windolive-app.exe'" -ErrorAction SilentlyContinue |
      Where-Object { $_.ExecutablePath -eq $Exe } |
      ForEach-Object { Get-Process -Id $_.ProcessId -ErrorAction SilentlyContinue })
  }

  Remove-Item -LiteralPath $AppLog, $Keys -ErrorAction SilentlyContinue
  Remove-Item -LiteralPath (Join-Path $env:USERPROFILE ".windolive\app.json") -ErrorAction SilentlyContinue
  if (Get-App) { throw "Windolive is already running from $Exe" }
  # If the app crashes, Windows keeps a dump of it here, read below.
  $Dumps = Join-Path ([IO.Path]::GetTempPath()) ("windolive-dumps-" + [Guid]::NewGuid().ToString("N"))
  $DumpKey = "HKLM:\SOFTWARE\Microsoft\Windows\Windows Error Reporting\LocalDumps\windolive-app.exe"
  New-Item -ItemType Directory -Force -Path $Dumps | Out-Null
  New-Item -Path $DumpKey -Force | Out-Null
  Set-ItemProperty -LiteralPath $DumpKey -Name "DumpFolder" -Value $Dumps
  Set-ItemProperty -LiteralPath $DumpKey -Name "DumpType" -Value 1 -Type DWord
  & $Start | Out-Null
  Start-Sleep -Seconds 8
  $App = Get-App | Select-Object -First 1
  if (-not $App) {
    Write-Host "no running windolive-app.exe from $Exe. Running now:"
    Get-CimInstance -ClassName Win32_Process -Filter "Name = 'windolive-app.exe'" | ForEach-Object { Write-Host "  $($_.ProcessId) $($_.ExecutablePath)" }
  }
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
  $SettingsHidden = $false
  $FakeKey = "check-msi-key-0123456789abcdef"
  if ($App -and $SettingsShown) {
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
      if ($text -match "planner: gemini" -and $text -match $TalkAnswer) { break }
    }
  }
  # Starting it again while it runs opens its Settings (no dead-end "already
  # running" box) and the second start exits.
  $SecondExited = $false
  $Reopened = $false
  if ($App) {
    & $Start | Out-Null
    Start-Sleep -Seconds 4
    $Running = @(Get-App)
    $SecondExited = $Running.Count -eq 1 -and $Running[0].Id -eq $App.Id
    $Reopened = $SettingsShown -and [Wl.U]::IsWindowVisible($Settings)
  }

  $Alive = $App -and -not $App.HasExited
  if (-not $Alive) {
    # What the check saw, and what Windows recorded if the app crashed.
    Write-Host "app found: $([bool] $App); tour shown: $TourShown; Settings shown: $SettingsShown; saved: $SettingsHidden; second start exited: $SecondExited"
    if ($App) { Write-Host "app process $($App.Id): exited $($App.HasExited), code $($App.ExitCode)" }
    Get-WinEvent -FilterHashtable @{ LogName = "Application"; Level = 1, 2; StartTime = (Get-Date).AddMinutes(-5) } -ErrorAction SilentlyContinue |
      Where-Object { $_.Message -match "windolive" } | Select-Object -First 4 |
      ForEach-Object { Write-Host "Windows event $($_.Id) ($($_.ProviderName)): $($_.Message)" }
    # Where each crash was: the stack of the thread that failed.
    $Cdb = Join-Path ${env:ProgramFiles(x86)} "Windows Kits\10\Debuggers\x64\cdb.exe"
    foreach ($Dump in @(Get-ChildItem -LiteralPath $Dumps -Filter "*.dmp" -ErrorAction SilentlyContinue | Sort-Object LastWriteTime)) {
      Write-Host "---- crash dump $($Dump.Name) ($($Dump.LastWriteTime.ToString('HH:mm:ss'))) ----"
      if (Test-Path -LiteralPath $Cdb) {
        & $Cdb -z $Dump.FullName -y "srv*$Dumps\sym*https://msdl.microsoft.com/download/symbols" -c ".ecxr; kn 40; q" 2>&1 |
          Select-Object -Last 60 | ForEach-Object { Write-Host "  $_" }
      } else {
        Write-Host "  no cdb.exe on this machine to read it"
      }
    }
  }
  Remove-Item -LiteralPath $DumpKey -Recurse -Force -ErrorAction SilentlyContinue
  # Only what this check started.
  Get-App | Stop-Process -Force -ErrorAction SilentlyContinue
  Get-CimInstance -ClassName Win32_Process -Filter "Name = 'python.exe'" -ErrorAction SilentlyContinue |
    Where-Object { $_.ExecutablePath -like "$BrainDir*" } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }
  # Read once the app is gone: it keeps its log open for writing.
  Start-Sleep -Seconds 1
  $Started = if (Test-Path -LiteralPath $AppLog) { [IO.File]::ReadAllText($AppLog) } else { "" }
  if (-not $Alive -or $Started -match "panic") {
    Write-Host "---- app.log (last 60 lines) ----"
    ($Started -split "`r?`n" | Select-Object -Last 60) | ForEach-Object { Write-Host $_ }
    Write-Host "---- end of app.log ----"
  }
  if (-not $Alive) { throw "the app exited at start. Log:`n$Started" }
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
  if ($Started -notmatch $TalkAnswer) { throw "the talk shortcut did nothing:`n$Started" }
  if (-not $SecondExited) { throw "a second start did not hand over to the running app" }
  if (-not $Reopened) { throw "a second start did not open Settings in the running app" }
  Write-Host "app: started, Settings saved an encrypted key, the talk shortcut answered, a second start opened Settings"
  $Started
}
