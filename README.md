<p align="center">
  <img src="assets/windolive-logo.svg" alt="WINDOLIVE" width="560">
</p>

<p align="center">
  <a href="https://github.com/mustafabushra/WINDOLIVE/actions/workflows/ci.yml"><img src="https://github.com/mustafabushra/WINDOLIVE/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D4?logo=windows" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/client-Rust-orange?logo=rust" alt="Rust client">
  <img src="https://img.shields.io/badge/brain-Python%203.11%2B-3776AB?logo=python&logoColor=white" alt="Python brain">
  <a href="https://github.com/mustafabushra/WINDOLIVE/stargazers"><img src="https://img.shields.io/github/stars/mustafabushra/WINDOLIVE?style=social" alt="GitHub stars"></a>
</p>

<p align="center"><b>The open-source AI agent for Windows that you talk to. It sees your screen and does the clicking.</b></p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#how-it-works">How it works</a> ·
  <a href="#use-any-model">Any model</a> ·
  <a href="#safety">Safety</a> ·
  <a href="#بالعربي">بالعربي</a>
</p>

---

**WINDOLIVE** is a voice-and-screen computer-use agent built for Windows. Say (or type) what you want, "open Notepad and write a shopping list", "find the invoice from March", "turn on dark mode", and WINDOLIVE watches the screen, plans each step with the model you choose, and acts through UI Automation or the mouse and keyboard, while a safety gate asks before anything you cannot undo.

- 🗣️ **Live conversation.** Press Ctrl+Space once and just talk. WINDOLIVE answers out loud, sees your screen as it changes, and works on your PC while you watch the pointer move: act, look, check, correct, until the job is done. Talk over it to interrupt; press Ctrl+Space again to end. Runs on Gemini Live (or OpenAI Realtime).
- 🚀 **Fast where it counts.** It reads the buttons and fields of the app in front through UI Automation and only falls back to a vision model when an app shows none. `open "Chrome"`, a link or a folder goes straight there instead of clicking through the Start menu. A strong model plans while a fast one checks, and only important steps (Return, Send, Save, opening something) are checked, never every click.
- 🧠 **Remembers and learns.** Tell it "remember: use Chrome, not Edge" or correct it once, and it keeps that for every later conversation. After a job works, say "save this" and it saves how it did it; or choose **Teach a job** in the tray and do it once yourself while it watches (it never records what you type in a password field). Everything it remembers is one small file you can open and edit from the tray.
- 🔄 **Updates itself, safely.** It looks for a new version 2 minutes after it starts and every 12 hours (or right away from the icon's menu: *Check for updates now*), downloads it only when it is signed with WINDOLIVE's update key, keeps a signed copy of the version you have, tells you with a Windows notification, and installs on one click (Windows asks for permission, because WINDOLIVE is installed for all users). If the new version does not start, it goes back to the old one by itself. Copies older than 0.8.0 have no updater: install the new version from the [Releases page](https://github.com/mustafabushra/WINDOLIVE/releases/latest).
- 🎙️ **Or push to talk.** Prefer one request at a time? Pick push to talk in Settings, hold Ctrl+Space, speak, let go. A bar at the top of the screen shows what it heard and every step. No console window, no PowerShell: paste your key in its Settings window.
- 🪟 **Windows-native.** A Rust client on Windows.Graphics.Capture, UI Automation, `SendInput` and low-level hooks. Per-monitor DPI aware. No Visual C++ runtime needed.
- 🧠 **Any model.** OpenAI, Anthropic Claude, Google Gemini, OpenRouter, DeepSeek, or a model on your own PC (Ollama, LM Studio, vLLM). One `vendor:model` string.
- ⚡ **Acts while it thinks.** The planner writes one command per line, and each line runs the moment it is complete. Quick yes/no judgments go to a fast decision model.
- 🎯 **Private mode.** Bind WINDOLIVE to one app (`--private notepad`): it sees only that app's windows and can act only there.
- 🖱️ **Background mode.** Acts inside the target app through UI Automation while your own mouse stays where it is.
- 🛑 **You are in charge.** Esc twice stops everything. Your mouse or keyboard takes over at once. Password fields are never read.
- 🔌 **MCP server.** Let Claude Code, Codex or Cursor drive Windows through the same safety gate (`windolive mcp`).
- 🔒 **No tracking.** Keys stay on your PC, encrypted for your Windows account. Timing logs stay on your PC. Optional anonymous version count, off until you say yes: see [Privacy](#privacy).

> **Status: early.** The first time you start it, WINDOLIVE's Settings asks for a key and whether it may use your mouse and keyboard. Say yes and it clicks and types for you; say no and it only shows each step it would take. Esc twice stops it at any moment. Please try it and [open an issue](https://github.com/mustafabushra/WINDOLIVE/issues) with what you find.

## Install

### Windows installer (MSI)

Download **`Windolive-windows-x64.msi`** from the [latest release](https://github.com/mustafabushra/WINDOLIVE/releases/latest) and run it. It installs:

- the **WINDOLIVE app** with a shortcut on the desktop and in the Start menu: it sits next to the clock, no console window. The installer opens it when it finishes
- the WINDOLIVE brain with its own signed python.org Python (nothing else to install)
- `windolive-windows`, the command line client, on your PATH

**"Windows protected your PC" / "Unknown publisher"?** That is expected: the MSI is not code-signed yet, and Windows SmartScreen shows this for any new unsigned app. Click **More info**, then **Run anyway**. The installer is built by GitHub Actions straight from this repository's source ([release workflow](.github/workflows/release.yml)), with build provenance attestations.

To check the file you downloaded is the one GitHub built, compare its hash with `SHA256SUMS` from the same release:

```powershell
Get-FileHash .\Windolive-windows-x64.msi -Algorithm SHA256
```

Code signing: see [CODE_SIGNING_POLICY.md](CODE_SIGNING_POLICY.md) (applying to the SignPath Foundation for free open-source signing). Privacy: [PRIVACY.md](PRIVACY.md).

### From source (PowerShell)

Needs [Git](https://git-scm.com), [Python 3.11+](https://www.python.org/downloads/windows/) and [Rust](https://rustup.rs).

```powershell
git clone https://github.com/mustafabushra/WINDOLIVE C:\windolive
cd C:\windolive
python -m venv .venv
.venv\Scripts\python -m pip install -e ".[dev]"
cargo build --release --locked --manifest-path clients\Cargo.toml -p windolive-windows
```

Keep the checkout path short (like `C:\windolive`): the Rust build can hit Windows' 260-character path limit in deep folders.

Build the MSI yourself with `pwsh clients\windows\packaging\build-msi.ps1` (pinned WiX 5).

## Quick start

**1. Start WINDOLIVE**: the installer opens it when it finishes, and later it is on the desktop and in the Start menu. The first time, its **Settings** window opens:

- pick the AI company (Google Gemini, OpenAI, OpenRouter, Anthropic or DeepSeek), click **Get a key**, and paste it. No PowerShell, no `setx`. The key is kept encrypted for your Windows account on this PC.
- pick the model (the recommended one is first; Gemini 4 Carbon for a Gemini key, Claude Sonnet 5.5 for an OpenRouter or Anthropic key)
- tick whether WINDOLIVE may click and type for you (off: it only shows each step)
- pick the talk shortcut (Ctrl+Space, Ctrl+Alt+Space or F9), how to talk (Live conversation or push to talk) and whether it starts with Windows
- by default it only stops to ask before risky steps (sending, deleting, paying). Tick "Ask me before every Enter or Space" if you want it more careful

**2. Look for its icon next to the clock.** WINDOLIVE has no window of its own. If you don't see the icon, click the **^** arrow by the clock (you can drag it onto the taskbar).

**3. Press Ctrl+Space and talk.** For example: *"open Notepad and write a shopping list"*. It answers out loud and does it; keep talking to change the plan, press Ctrl+Space again to end. (With push to talk: hold Ctrl+Space, speak, let go.) The bar at the top of the screen shows what it heard and each step (the bar is hidden from screenshots on purpose, so the AI never reads it). Or click the icon and type your request.

- Before the first task, it names every service that will see your screen. Nothing is sent before you agree.
- It asks again before anything you cannot undo (sending, deleting, paying).
- **Esc twice** stops everything. Moving your mouse or typing also takes over.
- Right-click the icon for Settings, real control on or off, the log, or quit. **Quit** during a task first stops it the way Esc twice does (any key or button it holds is let go), then closes.

**Which keys?** Any one key does the thinking and the clicking, and push to talk works with any key: with a Gemini, OpenAI or DeepSeek key that company turns your voice into text; with only a Claude (Anthropic) or OpenRouter key, Whisper runs on your PC (about 250 MB, downloaded once the first time you talk; you can type meanwhile). **The live conversation that talks back needs a Gemini or OpenAI key** (a free Gemini key is enough); add one next to your Claude key in Settings and Claude keeps doing the work. Arabic and other languages work. Keys set with `setx` still work; a key saved in Settings wins.

### Command line

**1. Try it with no key and no network.** The demo model is scripted and runs offline:

```powershell
windolive-windows --fake --text "show me a dry run"
```

`--fake` uses a test image instead of your screen, so nothing is captured.

**2. Pick a real model.** A key saved in the app's Settings is used here too, with the same model and safety settings. Or set one in the same terminal, for example:

```powershell
$env:OPENROUTER_API_KEY = "sk-or-..."      # or OPENAI_API_KEY, ANTHROPIC_API_KEY, GEMINI_API_KEY
$env:WINDOLIVE_PROVIDER = "openrouter:anthropic/claude-haiku-5.5"
```

No key? Run a local model with [Ollama](https://ollama.com) and use `ollama:<model>`: nothing leaves your PC.

**3. Give it a task on your real screen:**

```powershell
windolive-windows --text "open Notepad and type hello from WINDOLIVE"
```

Before the first frame, WINDOLIVE names every hosted service that will see your screen and waits for you to agree. Then it plans the task and shows each step. **Ctrl+C** stops the task the way Esc twice does (and prints `stopped`); a second Ctrl+C ends the program at once. The command line answers no to every confirmation the brain asks (it has no dialog), so a step that needs your OK is skipped, never run.

**4. Let it act inside one app** (Background mode, your pointer stays put):

```powershell
windolive-windows --private notepad --mode background --text "write a short shopping list"
```

**Modes:**

| Mode | What it does |
|---|---|
| `dry-run` (default) | Plans every step and shows it. Clicks and types nothing. |
| `background` | Acts inside the app named by `--private` through UI Automation. Your mouse and keyboard stay yours. |
| `guide` | Explains, points and draws on screen. Never acts. |
| `drive` | Real mouse and keyboard. Turned on in the app (its one-time question, or right-click the icon); the command line refuses it. |

The Python CLI also runs on Windows: `windolive run --provider fake:demo --decider local --text hi` (dry-run unless you pass `--live`).

## How it works

```mermaid
flowchart LR
    S[Screen stream<br/>Windows.Graphics.Capture] --> P
    V[Your voice or text] --> D
    D{Decision model<br/>for me? done? risky?} --> P
    P[Planner model<br/>one command per line] -->|each line as it is written| G
    D --> G
    G[Safety gate<br/>rules, risk, confirmation] --> E[Executor<br/>UI Automation / SendInput]
    E --> W[Windows]
    W -->|fresh frames| S
    U[You: Esc twice,<br/>mouse or keyboard] -.->|stop or take over| E
```

Two parts talk over a local WebSocket (`ws://127.0.0.1:8765`):

| Part | Language | Job |
|---|---|---|
| **Brain** (`src/windolive`) | Python | Planner, decision model, safety gate, tasks, speech-to-text, MCP server |
| **Client** (`clients/windows`) | Rust | Screen capture, UI Automation tree, input, Esc-twice hooks, consent |

**Fast commands.** The jobs most people ask for (show the desktop, volume up or down or to an exact level ("خلي الصوت 50"), mute, a screenshot, open YouTube, WhatsApp, Settings or Downloads, search Google or YouTube, close or switch a window, copy and paste...) run at once, with no model call: the brain recognizes them on your PC in Arabic (Saudi, Gulf, Egyptian, Levantine, standard) and English, from a built-in phrase set (`src/windolive/fast`). A request that is not clearly one of them (two jobs, a question, a "don't", an app it does not know, a phrase two commands fit) goes to the planner as before. They run through the same safety gate and mode as any other step. With Memory on, a request the planner did with only open-and-shortcut steps becomes fast next time, and saying "لا، غلط" / "no, that's wrong" right after a fast command sends that request to the planner from then on. Check a phrase with `windolive fast test "ورني سطح المكتب"`; `windolive fast list` and `windolive fast forget` show and clear what it learned.

**It does what you said, by name.**

- **Anything installed opens by its name**, also what is pinned to the taskbar or Start ("افتح كلاود كود اللي في الشريط"), and any window is minimized, maximized, closed, snapped or brought back by its name. Windows does these itself; no icon is hunted on the screen. Each one is checked, and a job that did not happen is never called done.
- **Several jobs in one sentence** ("ارفع الصوت وافتح التنزيلات ورتبها بالتاريخ") run in order, and **"صغّرها" / "minimize it"** is about the window of the last command, also in your next request.
- **When several things fit, it asks.** "Open the browser" with several Chrome profiles asks which one, by their names. Answer "دايم الشغل" / "always Work" and it stops asking; "اسألني عن البروفايل كل مرة" brings the question back.
- **Teach it in one sentence:** "إذا قلت الشغل افتح كروم وجيميل" / "when I say work open Chrome and Gmail".
- **Teach it by showing:** say "watch me do the weekly report", do it once, and press Esc twice. The bar says *Learning* and the app only watches. **Pause** on the bar stops the watching until you go on, the button beside it forgets the last step, and the bar shows the step it saw last. It reads the steps back, and once you save them, asking for "the weekly report" does it without a model. Passwords are never kept.
- **My lessons:** say "show my lessons" or right-click the icon. A card for each thing you taught, with buttons to run it, edit it step by step, rename it or delete it.
- **Files by name, in any folder of yours:** "move the file budget to the folder Trip", "open the folder Trip", then "where is it?". **Bluetooth:** "turn on bluetooth". **Windows:** "minimize all windows except Chrome".
- **Files, the Recycle Bin and recording** are done by Windows itself: "ضع الملف على سطح المكتب" moves the selected file and checks that it arrived (never replacing another), "فرغ سلة المحذوفات" asks once, "سجل الشاشة" and "وقف التسجيل" record the whole screen (no sound) into your Videos folder, and "سجل الشاشة 10 ثواني" stops by itself. It says it recorded only when the video is there.
- **"وش تعلمت مني؟" / "what did you learn?"** lists what it learned, and "انسى أمر الشغل" / "forget the phrase work" removes it.
- **"تراجع" / "undo"** takes the last command back, and said again the one before it (twenty steps). Each command records whether Windows can take it back and how; what cannot be reversed (a deleted file, an emptied bin) is said plainly, never promised.
- **Requests wait their turn.** Say the next thing while a job runs: it waits, the bar shows "next: …" with the count, and they run in order (eight in hand at most). "وقف" / "stop" ends the job and empties the queue, and the app says "stopped" only when the Windows side confirmed it. The volume and the brightness are set at once, beside the job.
- **"بعد دقيقتين" / "in two minutes"** is a real timer: "شغل البلوتوث وبعد دقيقتين قفله" turns it on now and off two minutes later.
- **My memory:** "لما أقول المتصفح أقصد فايرفوكس" / "when I say browser I mean Firefox". Your words win over the built-in names, always, and run without a model. The page "My memory" (Settings, More) shows every entry with edit and delete.
- **Recent problems** (Settings, More): what you asked, what failed and why, for the last five runs, in plain words, with a Copy button. The technical file is one click behind it.
- **"ورني الأرقام" / "show numbers"** puts a number on every button of the app in front; "اضغط 5" / "press 5" presses that one. The button is read again first, and Send or Delete still asks.
- **"وين أضغط؟" / "where do I click?"** is answered on the screen: a circle, an arrow or a box drawn over the place, for you to click. Nothing is clicked for you, and the drawing never gets in the way of the mouse.
- **"ما فهمني" on the control bar** keeps the request it got wrong, on this PC only. Right-click the icon to copy those requests, to paste to support yourself, or to delete them. Nothing is sent.
- **How accurate?** `python tests/command_accuracy.py` runs about 600 everyday phrases (Saudi, Egyptian, Levantine, standard Arabic, English) and prints how many ran the right command and how many ran a wrong one. CI runs it on every change.

The brain proves it is the one the client started (an HMAC handshake with a fresh token), so another program cannot pose as it.

**Pictures of the whole structure**, from the outside down to the code: [docs/architecture](docs/architecture/README.md).

[![Level 2: the main parts](docs/architecture/2-containers-en.png)](docs/architecture/README.md)

## Use any model

| Provider string | Uses |
|---|---|
| `openai:<model>` | OpenAI Responses API, streamed |
| `anthropic:<model>` | Anthropic Messages API, streamed |
| `gemini:<model>` | Google Gemini, streamed |
| `gemini-computer-use:<model>` | Gemini Computer Use, actions converted to commands |
| `openrouter:<model id>` | any model on OpenRouter |
| `deepseek:<model>` | DeepSeek, streamed |
| `ollama:<model>`, `lmstudio:<model>`, `vllm:<model>`, `openai-compatible:<model>` | local or self-hosted servers |
| `chatgpt:` | your ChatGPT plan through the Codex CLI you signed in with, no API key |
| `fake:demo` | scripted demo, offline, no key |

Keys come from environment variables (`OPENAI_API_KEY`, `ANTHROPIC_API_KEY`, `GEMINI_API_KEY`, `OPENROUTER_API_KEY`, `DEEPSEEK_API_KEY`, ...) or from the app's Settings, which keeps them in `%APPDATA%\Windolive\keys.bin`, encrypted for your Windows account (DPAPI). They are never written to logs. See [.env.example](.env.example).

## Command grammar

The planner writes one of these per line; the client runs each one as soon as it arrives:

```
move X Y            click X Y [left|right|middle] [xN]     double X Y
drag X1 Y1 X2 Y2    scroll X Y DX DY                        type "text"
press KEY[+KEY]     hold KEY | release KEY                  wait MS
press #N            type #N "text"      focus #N             (UI Automation element N)
open "Notepad"      say "short reply"   done "summary"
window minimize "Downloads"   (maximize, restore, close, front, left, right, sort_date...)   window desktop   window brighter   window dimmer   window move_files "Desktop"   window empty_bin   window record_start   window hide_icons   window save_as "Desktop/Report"
point X Y ["label"] circle X Y R  arrow X1 Y1 X2 Y2  highlight X Y W H   (Guide mode)
```

Simple requests like "scroll down", "next tab", "zoom in" or "type hello" skip the model entirely and run in about a millisecond, through the same safety gate.

## Use it from other agents (MCP)

```powershell
claude mcp add windolive -- windolive mcp
```

Tools include `windolive_observe`, `windolive_run_task`, `windolive_act`, `windolive_decide` and `windolive_stop`. Every command goes through the same safety gate.

## Safety

- **Dry-run by default.** Nothing is clicked or typed until you choose a mode that acts.
- **Asks before what you cannot undo.** Sending, deleting, purchases, payments and entering credentials ask first. Windows shell commands that delete, format or download-and-run are refused, and `open` never starts or switches to a shell (cmd, PowerShell, Terminal, WSL, script hosts), even from a misheard or partial name.
- **Esc twice stops everything** in every mode, and held keys are let go. The app's Quit and Ctrl+C on the command line stop the same way. If Windows refuses to let a key go, WINDOLIVE keeps it on its list and tries again before anything else is sent.
- **Your input wins.** Touching the mouse or keyboard while it acts stops the batch, also in the middle of a typed line or a pointer glide. If Windows silently drops the input hooks, WINDOLIVE notices the input they missed, counts it as yours, and puts the hooks back.
- **Only the intended window.** Each click and key is checked against its window right before it is sent; if another window came up there, or the app was restarted, it is refused.
- **Passwords stay out.** Password field values are never read, sent or acted on. Fields that look like passwords (by their name, also in Arabic) count too, and are painted gray in screenshots before they leave your PC.
- **Private mode fails closed.** No window of the target app means no frame, never a full-screen fallback.
- **A command runs once.** A command the brain sends twice is refused the second time.

### Known limits

- **Administrator windows.** Windows does not let a normal app type into, or see input in, a window running as administrator (and the UAC prompt). WINDOLIVE's input there is refused, and Esc twice may not reach it while such a window has focus. Do not run tasks next to elevated windows.
- **A window that appears in the same instant.** Every message is checked right before it is sent, but Windows has no way to make the check and the send one step, so a window that pops up in the few microseconds between them can still get it.
- **The screenshot is a moment old.** The model decides on a screenshot; if the screen changes before the step runs, the window check above is what stops a click on the wrong app, not the model.
- **Password painting is best effort.** It covers fields the app reports through UI Automation, in the app in front (whole screen) or the bound app (Private mode). Fields an app draws itself without UI Automation, and password fields in other windows on a full-screen frame, are not painted.
- **The Rust safety gate is not used yet.** `clients/brain/gate` matches the Python gate rule for rule (checked in CI), but only the Python gate decides at run time.
- **The command line never drives** the real mouse and keyboard; that needs the app's one-time consent.

Report vulnerabilities privately: see [SECURITY.md](SECURITY.md).

## Privacy

WINDOLIVE has no account and no tracking. Your screen, your text and your keys go only to the AI company you picked (or nowhere, with a local model). Full policy: [PRIVACY.md](PRIVACY.md).

**Anonymous version count (optional, off until you say yes).** So the project can see how many people run each version and whether updates reach them, Settings has a box *"Count me anonymously"*, off by default and never asked about in a pop-up. With it ticked, once a day the app downloads one tiny file from this repository's public [`count` release](https://github.com/mustafabushra/WINDOLIVE/releases/tag/count), named after its version:

```
https://github.com/mustafabushra/WINDOLIVE/releases/download/count/v-1.0.0.txt
```

and, on the first day a newer version runs, one more (`up-1.0.0.txt`). GitHub's public download count of each file is the whole statistic. There is no ID of any kind, no name, no keys, nothing from your screen or files, and no server of ours: it is the same kind of request as the update check. Untick the box to stop it. `windolive count show` prints exactly what is downloaded; `WINDOLIVE_NO_COUNT=1` turns it off for a whole PC. The numbers are public at [mustafabushra.github.io/WINDOLIVE/stats](https://mustafabushra.github.io/WINDOLIVE/stats/).

**الخصوصية بالعربي.** ما فيه حساب ولا تتبّع. فيه خيار واحد اختياري ومقفول إلا لو وافقت: *"احسبني بدون ما تعرفني"*. لو وافقت، التطبيق ينزّل مرة في اليوم ملف صغير من GitHub اسمه رقم النسخة (مثل `v-1.0.0.txt`)، وعدد مرات التنزيل هو العدّ كله. ما فيه رقم تعريف ولا اسم ولا مفاتيح ولا شي من الشاشة أو ملفاتك، وما فيه سيرفر خاص فينا. تقدر تقفله أي وقت من الإعدادات.

## Development

Every test runs offline on any OS: the Windows APIs have fakes that never touch the real screen, pointer or keyboard.

```bash
make venv            # the brain in .venv
make test            # brain tests and every Rust client test (end to end against the real brain)
make check-windows   # type-check the real Windows backends from Linux or macOS
make client-demo     # the Windows client with fake backends against a demo brain
```

On Windows, the [CI workflow](.github/workflows/ci.yml) also runs the client end to end against a fixture app on a real desktop (capture, UI Automation, hooks) and builds, installs and removes the MSI. See [clients/windows/README.md](clients/windows/README.md) for every Windows API the client uses and [CONTRIBUTING.md](CONTRIBUTING.md) to send a change.

## Roadmap

- [x] Drive mode (real mouse and keyboard) in the Windows app, with a one-time consent
- [x] Push-to-talk tray app (Ctrl+Space) with an on-screen bar
- [x] Live two-way voice conversation (Gemini Live) that acts while you talk
- [x] UI Automation first, direct `open`, split planner and checker (0.7.0)
- [x] Signed auto-update that rolls back to the previous version if an update fails (0.8.0)
- [x] Memory of your preferences and of what worked before, in a file you can read and edit (0.8.0)
- [x] Learn a task by watching you do it once (0.8.0)
- [x] Speech-to-text on your own PC for push to talk (Whisper, when your key has no speech of its own)
- [x] Commands by name: installed apps, windows, follow-ups, several jobs at once, asking when several things fit, and an accuracy figure for every version (0.9.7)
- [x] Says which part of a request did not happen and why, points at what it is about to change, and comes back by itself when the live connection drops (0.9.8)
- [x] Sets the volume and a laptop's brightness to the exact level you say, and reads it back (0.9.9)
- [x] Never calls a step done that nobody saw; saves a document by name, hides the desktop icons and searches the Microsoft Store in one line; finds, opens and fills your own folders by name, and records the screen itself (0.9.10)
- [x] A queue for requests, a stop the Windows side confirms, undo with a record per command, timers, "My memory", "Recent problems", and the owner's real requests as tests with every version (0.9.11)
- [x] 0.9.12: the owner's 0.9.11 test: the report button no longer blocks a direct command, Win+D is not repeated, long search links, new direct commands (all windows, close Start, timed recording, a new message that is never sent), recipes kept after two identical successes
- [x] 0.9.13: the owner's 0.9.12 test: delete by name to the Recycle Bin (asked once, checked), a filled-in Gmail compose page that is never sent, no "done" before the result, 250 page controls with fields first, a moved control found by its name, a typed value read back, a question instead of a repeated step
- [x] 0.9.14: the owner's 0.9.13 test: "done" only where something checked the result (typed text read back, a copy checked against the clipboard, otherwise "I could not check"), an email address is never written from hearing and people are kept by name, a note typed and saved by name without a model, a memory that learns from the same answer twice and from "no, I meant ...", every step of every request on the "Recent problems" page with an undo button, and what was done and what was not when a job stops half way
- [x] 0.9.15: the root fix after the owner's 0.9.14 test, in six parts: one record per request that the code owns; the screen recording's state from the Windows client with every result; one way to ask "which one?" (the code asks, the answer runs in code); general rules for a model's lines read from that record (no delete of a name nobody said, no repeat of a delete or move that worked); the person's own words are run when the voice answered and sent nothing; the log of the last runs is kept and a data file that could not be read is copied before it is written over
- [x] 0.9.16: a browser extension for Chrome and Edge reads the page from inside (fields and buttons by name, filled the way typing does and checked), through a small bridge on the same computer; without it, or whenever the page cannot be matched for sure, pages are read as before
- [x] 0.9.17: typed text goes over in one paste and is read back (the clipboard is put back, and the text stays out of clipboard history); Save as writes the name into the dialog's own field and checks it, so a note is saved into the folder asked for; keys sent with an `open` wait for that program's window; Return on the page of Notepad, Word or WordPad is not asked about; a search with a browser profile runs once; "do a search" with nothing named looks at the screen first
- [x] 0.9.18: one record per request that every entry goes through: "done" is said only when the PC showed it, else "I could not confirm it"; the same command in other words runs once; a failed request is tried twice at most; a job cut off half way says what was done; "write" opens a new page and a follow-up stays on the same one; one question for "clear it and write"; a request that is not clear gets one short question; numbers are checked against the page's text
- [x] 0.9.19: the live voice plays without breaks while its words are checked ahead of it; the microphone opens with the shortcut while the conversation connects, and what is said meanwhile is kept on the PC (30 s at most) and sent first; a short request becomes a whole email, reply, summary, report or translation, checked against your own words, and you send it; you can break in at an ordinary level while it talks; a command is understood in any wording and asked about when unsure; a job ends as done only for what you asked; a slow program no longer holds the app; long jobs go on while they get somewhere
- [x] 0.9.20: the app's own "talking to me?" takes the answer the voice sends and no longer comes for clear requests; a long text goes into a slow program at the pace it is read, and one it did not take is said so; a box that holds other text is cleared before writing; a video's full screen is its player's button; "done" with no step is sent back
- [x] 1.0.0: the same app as 0.9.20, also packaged for the Microsoft Store (MSIX), where Microsoft signs it so Windows Smart App Control lets it run; the Store copy is updated by the Store, starts with Windows through the Store's own startup task, and comes without the browser extension and the command-line launchers
- [x] 1.0.1: steadier steps: a click that just misses goes to the control it names, the model reads back what each earlier step pressed and whether the screen changed, and it is told early when steps bring nothing new
- [x] Reliability pass: input that Windows refuses, per-message window checks, password fields painted out of screenshots, lost hooks, stop on Quit and Ctrl+C
- [ ] Code-signed MSI (applying to [SignPath Foundation](https://signpath.org) for free open-source signing) and `winget install windolive`
- [ ] Multi-monitor sessions that follow the app across screens

Ideas and pull requests are welcome. If WINDOLIVE is useful to you, a ⭐ helps other Windows users find it.

## بالعربي

**WINDOLIVE** وكيل ذكاء اصطناعي مفتوح المصدر لويندوز: تكلّمه أو تكتب له المهمة، فيشوف الشاشة ويخطط الخطوات وينفذها بنفسه داخل تطبيقاتك.

- يشتغل مع أي نموذج: OpenAI و Claude و Gemini و OpenRouter و DeepSeek، أو نموذج محلي على جهازك عبر Ollama بدون إنترنت.
- **محادثة حيّة:** اضغط **Ctrl+Space** مرة وحدة وتكلّم عادي. يرد عليك بصوت، ويشوف شاشتك، ويشتغل على الجهاز وأنت تشوف الماوس يتحرك. تقدر تقاطعه وهو يتكلم، وتضغط Ctrl+Space مرة ثانية عشان تقفّل المحادثة. يشتغل على Gemini Live.
- شريط صغير فوق الشاشة يوريك وش سمع ووش قاعد يسوي.
- **أسرع:** يقرأ أزرار البرنامج اللي قدامك مباشرة من ويندوز بدال ما يخمّن من صورة الشاشة، ويفتح البرامج والروابط والمجلدات على طول، ويتأكد بس بعد الخطوات المهمة (الإرسال والحفظ والفتح)، مو بعد كل ضغطة.
- **يتذكّر ويتعلّم:** قل له "تذكّر: استخدم كروم مو إيدج" أو صحّح له غلطة مرة وحدة، ويتذكرها في كل مرة بعدها. ولما تخلص مهمة صح قل له "احفظ الطريقة". أو اختر **Teach a job** من الأيقونة وسوّ المهمة بنفسك مرة وهو يتفرّج، وما يسجّل أبداً اللي تكتبه في خانة كلمة السر. وكل اللي يتذكره في ملف واحد صغير تفتحه وتعدّله من الأيقونة.
- **يحدّث نفسه بأمان:** ما ينزّل نسخة جديدة إلا إذا كانت موقّعة بمفتاح WINDOLIVE، ويحتفظ بنسخة موقّعة من نسختك الحالية، ويثبّت بضغطة وحدة. وإذا النسخة الجديدة ما اشتغلت يرجع للقديمة لحاله.
- **أوامر سريعة:** الأشياء اللي يطلبها أغلب الناس ("ورّيني سطح المكتب"، "ارفع الصوت"، "اكتم الصوت"، "خذ سكرين شوت"، "افتح اليوتيوب"، "افتح الواتس"، "ابحث عن ... في يوتيوب"، "سكّر النافذة"...) تنفذ فوراً بدون ما ينتظر النموذج، ويفهمها باللهجة السعودية والخليجية والمصرية والشامية والفصحى والإنجليزي. إذا الطلب مو واضح أنه أمر واحد (مهمتين، سؤال، "لا تسوي"، برنامج ما يعرفه) يعطيه للنموذج مثل قبل.
- **يتعلّم من استخدامك:** الطلب اللي ينفذه النموذج صح بخطوات بسيطة (فتح برنامج أو رابط أو اختصار) يصير سريع المرة الجاية. وإذا نفّذ أمر سريع غلط قل له "لا غلط" على طول، وما يعيده بنفس الطريقة أبداً.
- **ينفذ اللي قلته بالاسم:** يفتح أي برنامج مثبت أو في الشريط باسمه ("افتح كلاود كود اللي في الشريط")، ويصغّر ويكبّر ويسكّر أي نافذة باسمها، ويتأكد إن الأمر صار فعلاً.
- **يفهم الكلام المتتابع:** "افتح التنزيلات" وبعدها "صغّرها"، أو كل شي في جملة وحدة: "ارفع الصوت وافتح التنزيلات ورتبها بالتاريخ".
- **يسألك إذا فيه أكثر من خيار:** لو عندك أكثر من بروفايل في كروم يسألك أي واحد. قل "دايم الشغل" وما يسألك مرة ثانية.
- **تعلّمه بجملة:** "إذا قلت الشغل افتح كروم وجيميل".
- **تعلّمه بالمشاهدة:** قل "بعلمك كيف أسوي التقرير"، وسوّها قدامه مرة، واضغط Esc مرتين. الشريط يكتب "أتعلم" وهو يشوف بس. يقرأ لك الخطوات، وبعد ما تحفظها اطلبها باسمها ويسويها مباشرة. كلمات السر ما تنحفظ.
- **الملفات بالاسم وفي أي مجلد سويته:** "انقل ملف الميزانية إلى مجلد الرحلة"، "افتح مجلد الرحلة"، وبعدها "وينه؟". **تسجيل الشاشة:** "سجل الشاشة 10 ثواني". **"وش تعلمت مني؟"** يعدد لك اللي تعلمه، و"انسى أمر الشغل" يحذفه. **البلوتوث:** "شغل البلوتوث". **النوافذ:** "صغر كل النوافذ إلا كروم".
- **"ورني الأرقام"** تحط رقم على كل زر في البرنامج اللي قدامك، وتقول **"اضغط 5"** فيضغطه.
- **"وين أضغط؟"** يرسم لك دائرة أو سهم على المكان في شاشتك.
- **"دروسي":** قل "وريني دروسي" أو افتحها من الأيقونة. كل درس علمته له بطاقة بأزرارها: شغّل، عدّل خطوة خطوة، غيّر الاسم، احذف. وأنت تعلّمه تقدر تضغط "وقفة" أو "امسح آخر خطوة" من الشريط.
- **"تراجع"** ترجّع آخر أمر، وزر **"ما فهمني"** في الشريط يحفظ الأمر اللي غلط فيه على جهازك بس، وتقدر تنسخه أو تحذفه.
- ما يفتح أبداً موجّه الأوامر أو PowerShell، حتى لو سمع الاسم غلط.
- ما يوقف يسألك كل خطوة: يسأل بس قبل الأشياء الخطيرة (الإرسال والحذف والدفع).
- في الإعدادات تختار: تسمح له يتحكم بالماوس والكيبورد؟ إذا لا، يعرض لك الخطوات بس وما ينفذ شي.
- الوضع الخاص: تربطه بتطبيق واحد فقط فلا يشوف ولا يلمس غيره.
- ضغطتين على Esc توقف كل شي، وتفك أي زر أو مفتاح ماسكه. وإذا اخترت Quit وهو يشتغل، يوقف المهمة بنفس الطريقة وبعدين يقفل.
- يتأكد من النافذة قبل كل ضغطة وكل حرف. إذا طلعت نافذة ثانية مكانها، يرفض.
- خانات كلمات السر ما يقرأها أبداً، ويغطيها بلون رمادي في صور الشاشة قبل ما تطلع من جهازك.
- **حدود لازم تعرفها:** ما يقدر يكتب في نافذة شغّالة كمسؤول (Administrator) ولا في نافذة UAC، وممكن Esc ما يوصله وهي قدام. تغطية كلمات السر في الصور تشمل الخانات اللي يعلن عنها البرنامج لويندوز، مو كل خانة يرسمها البرنامج بنفسه.

**كيف مبني؟** مخططات البرنامج كاملة بالعربي، من برا لين الكود: [docs/architecture](docs/architecture/README.md#المعمارية).

التثبيت: نزّل ملف `Windolive-windows-x64.msi` من صفحة [الإصدارات](https://github.com/mustafabushra/WINDOLIVE/releases/latest) وشغّله.

إذا طلعت لك رسالة **"Windows protected your PC"** أو **"Unknown publisher"** فهذا طبيعي: البرنامج جديد وما عليه توقيع رقمي للحين، وويندوز يطلّع هالرسالة لأي برنامج جديد بدون توقيع. اضغط **More info** ثم **Run anyway**. الملف ينبني تلقائياً على GitHub من الكود اللي في هذا المستودع، وتقدر تتأكد منه بمقارنة ناتج `Get-FileHash` بالقيمة اللي في ملف `SHA256SUMS` في نفس الإصدار.

بعد التثبيت:

1. **WINDOLIVE** يفتح لحاله أول ما يخلص التثبيت، وبعدها تلقاه على سطح المكتب وفي قائمة ابدأ. أول مرة تفتح لك نافذة **الإعدادات**: اختر الشركة (مثلاً Google Gemini) واضغط **Get a key** وانسخ المفتاح والصقه، بدون PowerShell. المفتاح ينحفظ مشفّر على جهازك.
   - **الضغط مع الكلام (Push to talk) يشتغل مع أي مفتاح:** لو عندك مفتاح Claude أو OpenRouter بس، يحوّل صوتك لنص على جهازك نفسه (Whisper، حوالي 250 ميجا ينزل مرة وحدة أول ما تتكلم، وتقدر تكتب لين يخلص). **المحادثة الحيّة اللي يرد عليك فيها بصوت تحتاج مفتاح Gemini (مجاني) أو OpenAI.** أضف مفتاح Gemini مع مفتاح Claude، وClaude يكمّل الشغل.
2. أيقونته تطلع جنب الساعة. إذا ما شفتها اضغط السهم **^**.
3. اضغط **Ctrl+Space** مرة وتكلّم، واضغطه مرة ثانية لما تخلص. (لو تبي الطريقة القديمة: اختر Push to talk في الإعدادات، واضغط مع الاستمرار وتكلّم.) أو اضغط على الأيقونة واكتب طلبك. **Esc مرتين** يوقف كل شي.

إذا عجبك المشروع، نجمة ⭐ تساعد غيرك يلقاه.

## Credits

WINDOLIVE is a Windows-focused fork of [Freefall](https://github.com/walidboulanouar/freefall) by the Freefall contributors, released under the MIT License. The brain, the safety gate and the original Windows client come from that project; WINDOLIVE carries them forward as a Windows-first product.

## License

MIT. See [LICENSE](LICENSE).

[![Star History Chart](https://api.star-history.com/svg?repos=mustafabushra/WINDOLIVE&type=Date)](https://star-history.com/#mustafabushra/WINDOLIVE&Date)
