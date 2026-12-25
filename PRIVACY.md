# Privacy policy

WINDOLIVE has no account and no tracking. The project collects nothing.
The only exception is an anonymous version count, off until you say yes
(below), which sends nothing about you.

- **What WINDOLIVE sends, and to whom.** While a task runs, WINDOLIVE sends
  screen frames, the text of the app being acted on (never password fields),
  your typed task and, when you use push to talk, your voice, to the model
  providers **you** configure (for example OpenAI, Anthropic, Google, OpenRouter
  or DeepSeek). Before the first frame, it names every hosted service that will
  receive it and waits for your consent. With a local model (Ollama, LM Studio,
  vLLM) nothing leaves your computer.
- **Keys** come from environment variables or from the app's Settings, which
  keeps them in `%APPDATA%\Windolive\keys.bin`, encrypted for your Windows
  account (DPAPI). They are never written to logs.
- **Password fields.** Their values are never read or sent, and the app paints
  them gray in screen frames before a frame leaves your computer (fields the
  app in front reports through UI Automation; see the README's Known limits).
- **Update check.** The app checks 2 minutes after it starts and then every
  12 hours (turn it off with the environment variable `WINDOLIVE_NO_UPDATE=1`);
  `windolive update` checks once. Each check is one anonymous GET to the GitHub
  releases API, with two headers (`Accept`, `User-Agent: Windolive-update-check`)
  and no machine or user id. Downloads come from GitHub's release servers.
- **Anonymous version count (opt-in).** Off until you tick "Count me
  anonymously" in Settings; the app never asks about it in a dialog. Then, at most once a UTC
  day, the app downloads one tiny file from this repository's public
  `count` release on GitHub, named after its version (`v-1.0.0.txt`), and
  on the first day a newer version runs, one more (`up-1.0.0.txt`). The
  request is a plain GET like the update check: two headers (`Accept`,
  `User-Agent: Windolive-count`), no cookies, no body, no id of any kind.
  GitHub's public download count of each file is the whole statistic; the
  project runs no server for it. GitHub sees the connection's IP address,
  as for any download. On your PC the app keeps only the last day and
  version it counted (`%LOCALAPPDATA%\Windolive\updates\count.json`), so
  it counts once a day and can tell an update; unticking the box deletes
  it. `windolive count show` prints exactly what is downloaded;
  `WINDOLIVE_NO_COUNT=1` turns it off for the whole PC. Code:
  `src/windolive/count.py`, `.github/workflows/count.yml`.
- **Local files.** Timing logs and task history stay on your computer.
- **"It got me wrong" list.** Pressing that button on the control bar keeps
  the request and the steps it ran, as text, in
  `%LOCALAPPDATA%\Windolive\missed.txt` (the last 50). What was typed into
  other apps is replaced by its length, and no picture is kept. It is never
  sent: the "Recent problems" page copies it for you to share if you want, or
  deletes it.
- **Record of the last five runs.** So that "Recent problems" can show what
  went wrong after the app was closed, the requests, the steps and the errors
  of the last five runs are kept as text in
  `%LOCALAPPDATA%\Windolive\history.jsonl`, with the version, date and time.
  What was typed into other apps is never kept, and no picture is. It is never
  sent, and the page's Clear button deletes it.
- **My memory.** What you tell it to remember ("when I say X I mean Y", your
  preferred browser) is kept in `my-memory.json` in the same folder, shown on
  the "My memory" page, where you can edit and delete each entry. While Memory
  is on, what Windolive remembers about you (`memory.json`: your people, your
  style, your preferences) goes to the AI model you picked with your spoken
  requests, and with requests to write a text (an email, a reply, a report).
  An email address you keep for a person is not sent with the request: your PC
  fills it in. It can be seen in the screenshot once the message is open.
- **Names of open windows.** In full-screen mode with real control, the titles
  of the windows that are open go to the AI model you picked together with the
  screenshot, so it can switch to the right one. When Windolive is limited to
  one app, no other app's name leaves your PC.
- **Provider policies.** Data you send to a model provider is handled under
  that provider's own privacy policy.
- **Uninstall.** Remove WINDOLIVE from Settings > Apps > Installed apps. Your
  local logs are in your user profile and can be deleted by hand.

Questions: open an issue at https://github.com/mustafabushra/WINDOLIVE/issues.
