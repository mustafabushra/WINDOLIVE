"""Per-run bridge from the streaming planner to an acknowledging client."""

import base64
import math
import os
import re
import uuid
from urllib.parse import unquote
from contextlib import suppress

from .. import draw
from ..act.quartz import DryRunBackend
from ..act.executor import Executor, ExecResult
from ..brain.loop import SAVES, STOPPED_BEFORE_SEND, Brain
from ..clock import ActionTiming
from ..commands import (
    FILE_ACTIONS,
    COORD_VERBS,
    ELEMENT_REF_VERBS,
    GUIDE_VERBS,
    MUTATING,
    Command,
    client_line,
    command_element,
    describe_command,
    element_describe,
    element_names,
    parse_line,
    quote,
)
from ..elements import _clean_text
from ..fast import buttons, files, mail, named, speak
from ..fast.matcher import clean
from ..fast.matcher import match as match_fast
from ..fast.plan import closes_as_said, finishes, longer_name, named_browser, windows_named
from ..fast.text import fold, is_arabic
from ..instant import is_browser
from ..picture import Picture
from ..platforms import resolve_platform
from ..act.keys import normalize_key
from ..safety import plain
from ..safety.gate import MODIFIER_KEYS, SafetyGate, Verdict, _unside, presses_return, window_closes
from ..tasks.routines import Recording


def target(cmd, frame):
    if cmd.verb in ELEMENT_REF_VERBS:
        el = cmd.args["element"]
        return dict(x=el["x"] + el["w"] // 2, y=el["y"] + el["h"] // 2, display=frame.meta.get("display", 0))
    if cmd.verb not in COORD_VERBS:
        return None
    a = cmd.args
    return dict(
        x=a.get("x", a.get("x1")),
        y=a.get("y", a.get("y1")),
        display=frame.meta.get("display", 0),
    )


CLIPBOARD_NOTICE = "I copied a picture to your clipboard. It replaced what you had copied before."

# Windows Drive types one character per SendInput call with a 15 ms pause
# (keys.rs TYPE_GAP_MS, public #939, #1129): 1,000 characters take about 15 s,
# inside the 30 s the brain waits for a command. A longer line is refused here
# before it gets a command id, and the model is told to split it.
WINDOWS_DRIVE_TYPE_CHARS = 1_000


def type_too_long(cmd: Command, mode: str, platform: str | None) -> str | None:
    """The refusal for a Windows Drive `type` line over
    WINDOWS_DRIVE_TYPE_CHARS characters, else None."""
    if cmd.verb != "type" or mode != "drive" or resolve_platform(platform) != "windows":
        return None
    n = len(cmd.args.get("text", ""))
    if n <= WINDOWS_DRIVE_TYPE_CHARS:
        return None
    return (
        f"type of {n} characters refused: Windows Drive types at most {WINDOWS_DRIVE_TYPE_CHARS} "
        f"characters in one type line. Nothing was typed. Split the text into type lines of at most "
        f"{WINDOWS_DRIVE_TYPE_CHARS} characters each."
    )


def crop_png(frame, a):
    """`copy X Y W H`: that region of `frame` as a base64 PNG with its size,
    clipped to the frame, or None when nothing of it is inside."""
    try:
        img = Picture.from_jpeg(frame.jpeg)
        box = (max(0, a["x"]), max(0, a["y"]), min(img.width, a["x"] + a["w"]), min(img.height, a["y"] + a["h"]))
        if box[2] - box[0] < 2 or box[3] - box[1] < 2:
            return None
        crop = img.crop(box)
        png = crop.png()
    except Exception:
        return None
    return dict(png=base64.b64encode(png).decode("ascii"), width=crop.width, height=crop.height)


# Coordinate lines that post no input and read the turn's own frame (the
# brain crops inspect's zoom from it before the client runs the line): a
# screen that changed since cannot make them act on the wrong thing.
READS_ITS_FRAME = frozenset({"inspect"})


def stale(cmd, frame, latest, now):
    if cmd.verb in ELEMENT_REF_VERBS:
        return False  # the client re-reads the element itself before acting
    if cmd.verb in READS_ITS_FRAME:
        return False  # posts no input; its zoom comes from the turn's own frame (public #938)
    point = target(cmd, frame)
    if not point or latest is frame or now - frame.t <= 1.5:
        return False
    if (frame.width, frame.height, frame.meta.get("display")) != (
        latest.width,
        latest.height,
        latest.meta.get("display"),
    ):
        return True
    if frame.jpeg == latest.jpeg:
        return False
    x, y = point["x"], point["y"]
    u, v = cmd.args.get("x2", x), cmd.args.get("y2", y)
    box = (min(x, u) - 8, min(y, v) - 8, max(x, u) + 9, max(y, v) + 9)

    def pixels(f):
        return Picture.from_jpeg(f.jpeg).crop(box).pixels.tobytes()

    return pixels(frame) != pixels(latest)


def _reported_name(name: str) -> str:
    """A client's held-key name as the gate names it: mouse_left -> mouse,
    ctrl -> control, alt -> option, win -> cmd, rightctrl -> control. A name
    normalize_key does not know stays as sent, lowercased."""
    k = name.strip().lower()
    if k.startswith("mouse"):
        return "mouse"
    return _unside(normalize_key(k, spellings=False) or k)


CONFIRM_S = 60  # how long a question waits for its answer; then it is a no


class WireGate(SafetyGate):
    def __init__(self, session, decider):
        self.s = session
        cfg = session.cfg
        live = session.mode != "dry-run"
        super().__init__(
            decider,
            live=live,
            confirm=self.ask,
            threshold=cfg.risk_threshold,
            timeout_s=cfg.risk_timeout_s,
            # risk_check = "off" only applies to dry runs. In background and
            # drive mode, sends, deletes, purchases, payments and credentials
            # are always risk-checked, whatever the config file says; they ask
            # first unless the user turned confirmations off in the app.
            mode=cfg.risk_check if not live else "mutating",
            confirmations=getattr(session, "confirmations", True),
            platform=getattr(session, "platform", None),
            fast_path=cfg.risk_fast_path,
            ask_unknown_focus=getattr(cfg, "ask_unknown_focus", True),
        )

        self.unanswered = False  # the last question ran out of time
        # The lines a fast command runs: the request itself said them.
        self.asked_for: frozenset[str] = frozenset()
        self.held = session.held
        self.line = session.typed_line

    def reported_held(self) -> set[str]:
        """Keys the client says are down (client.state `held`), named as the
        gate names them (mouse_left is the mouse). The Windows and Linux
        clients send ctrl, alt and win, the gate's rules say control, option
        and cmd, so each name goes through normalize_key and loses its side
        (rightctrl is control). A report the gate cannot read counts as every
        modifier held."""
        names = self.s.state.get("held") or []
        if not isinstance(names, list) or not all(isinstance(k, str) for k in names):
            return set(MODIFIER_KEYS)
        return {_reported_name(k) for k in names}

    # The gate's own held set holds only keys it approved; the client
    # reports what is really down. After a desync (a reconnect with cmd
    # still down, the set cleared on Paused or Listening) either can miss a
    # key, so a key either one holds counts: `press delete` under a reported
    # cmd asks like `press cmd+delete`.
    def held_keys(self, held=()):
        return super().held_keys(set(held) | self.reported_held())

    def mouse_held(self, held=()):
        return super().mouse_held(set(held) | self.reported_held())

    def question(self, cmd, verdict):
        """What the line does, for the person who has to say yes or no."""
        s = self.s
        frame = s.ring.newest()
        task = s.tasks.get(s.current) if s.current is not None else None
        return plain.question(
            cmd,
            verdict.reason,
            verdict.target,
            app=s.target_app or "",
            request=task.title if task is not None else "",
            typed=self.typed_line if presses_return(cmd) else "",
            size=(frame.width, frame.height) if frame is not None else None,
        )

    async def ask(self, cmd, verdict):
        s = self.s
        key = uuid.uuid4().hex
        await s.label("Waiting for you")
        # A floor on the target names what the line lands on: `press space
        # (button "Delete selected")`, `press #2 (button "OK" in dialog ...)`.
        target = (
            verdict.reason.removeprefix("target is ")
            if verdict.reason.startswith("target is ")
            else (verdict.reason if verdict.reason.startswith("the focused element") else "")
        )
        what = f"{cmd.raw} ({target})" if target else describe_command(cmd)
        with s.waiting_for_user():
            approved = await s.request(
                key,
                "confirm.request",
                CONFIRM_S,
                confirm_id=key,
                cmd_id=s.cmd_id,
                summary=what + (" (held: " + ", ".join(sorted(self.held)) + ")" if self.held else ""),
                countdown_s=CONFIRM_S,
                question=self.question(cmd, verdict),
            )
        self.unanswered = approved is None
        await s.label("Working")
        return approved is True

    def _ordered_verdict(self, cmd, v):
        v = super()._ordered_verdict(cmd, v)
        if v.action == "confirm" and window_closes(cmd) and (cmd.raw in self.asked_for or self._told_to_close(cmd)):
            # "Close Chrome" is the yes. The window is asked to close as its X
            # does (never killed), so an app with unsaved work still asks.
            return Verdict("allow", "the user asked to close it", v.risk, v.decision_ms, v.backend)
        return v

    def _told_to_close(self, cmd) -> bool:
        """The model writes it, but the request itself says "close Edge"."""
        key = getattr(self.s, "current", None)
        task = self.s.tasks.get(key) if key else None
        return task is not None and closes_as_said(task.title, str(cmd.args.get("text") or ""))

    async def finalize(self, cmd, v):
        v = self.ordered_verdict(cmd, v)
        s = self.s
        await s.emit(
            "computer.safety.finished",
            cmd_id=s.cmd_id,
            outcome="block" if v.action == "deny" else v.action,
            risk=v.risk,
            reason=v.reason,
        )
        self.unanswered = False
        v = await super().finalize(cmd, v)
        if v.action == "deny" and self.unanswered:
            # Not a no, and not a broken connection: the agent says so.
            v.reason = v.reason.replace(
                "(not confirmed)", f"(not confirmed: nobody answered the question on screen in {CONFIRM_S} s)"
            )
        return v


class DryRunOnly(ValueError):
    """A scripted (fake:) planner asked to act outside dry-run."""

    MESSAGE = (
        "The Demo model is scripted and runs in dry-run only. "
        "Switch to Dry-run, or pick a real model for Background or Drive."
    )

    def __init__(self, message: str = MESSAGE):
        super().__init__(message)


# How the apps name each keyed vendor (Settings > Models).
VENDOR_NAMES = {
    "openrouter": "OpenRouter",
    "openai": "OpenAI",
    "anthropic": "Anthropic",
    "gemini": "Gemini",
    "deepseek": "DeepSeek",
    "vercel": "Vercel AI Gateway",
    "typesafe": "Typesafe",
}


class MissingKey(ValueError):
    """The chosen model needs an API key that is not set (code `missing_key`).

    The message leads with "No key for <provider>." so it survives the Mac
    overlay's 40 characters."""

    def __init__(self, vendor: str, env: str, platform: str | None = None):
        """`platform`: the client's, from session.create (the Mac app sends none)."""
        self.vendor, self.env = vendor, env
        name = VENDOR_NAMES.get(vendor, vendor)
        if os.environ.get("WINDOLIVE_APP_KEYS") is not None:
            # Windolive.app started this brain (cli.APP_KEYS_ENV) and strips
            # inherited keys from it: a variable would never reach it.
            super().__init__(f"No key for {name}. Paste it in Settings > Models.")
        elif platform == "windows":
            # The Windows client has no settings screen. The brain keeps the
            # user's environment, and setx keeps the key for every later start.
            super().__init__(f"No key for {name}. Run setx {env} <your key> in a terminal, then start Windolive again.")
        elif platform == "linux":
            super().__init__(
                f"No key for {name}. Run export {env}=<your key>, then start Windolive from that terminal."
            )
        else:
            super().__init__(f"No key for {name}. Add it in Settings > Models, or export {env}=<your key>.")


SCRIPTED_VENDORS = {"fake"}


def scripted(spec: str | None) -> bool:
    """True for providers that replay a fixed script instead of looking at the screen."""
    return (spec or "").partition(":")[0].strip().lower() in SCRIPTED_VENDORS


class WireSink(Executor):
    def __init__(self, session, scripted=False):
        super().__init__(DryRunBackend(), session.clock)
        self.s = session
        # Set when a scripted planner drives this sink: its lines never leave dry-run.
        self.scripted = scripted
        self.clipboard_said = False
        # The brain's stop check (SessionBrain sets it): asked again after the
        # last await before a line is posted.
        self.stopping = lambda: False
        self.releasing = lambda: False

    async def execute(self, cmd, frame):
        s = self.s
        if self.scripted and not s.scripted_ok(s.mode):
            return ExecResult(cmd, error="dry_run_only")
        if s.mode == "guide" and cmd.verb not in GUIDE_VERBS:
            # The brain refuses these first; this holds even if a caller skips it.
            return ExecResult(cmd, error="guide_mode: Guide never acts")
        if cmd.verb == "say":
            await s.emit("say", text=cmd.args["text"])
        if cmd.verb == "task":
            await s.publish_tasks()
        if s.local:
            s.sent_cmd_id = s.cmd_id  # runs here, in the brain: not withdrawn
            res = await super().execute(cmd, frame)
            if cmd.verb == "scroll" and res.error is None:
                s.last_scroll = (s.clock.now(), cmd.args["dx"], cmd.args["dy"])
            return res
        s.validate_mode(s.mode)
        if stale(cmd, frame, s.ring.newest(), s.clock.now()):
            return ExecResult(cmd, error="stale_target")
        if cmd.verb == "inspect":
            await s.emit("ink.draw", shape="rect", params=cmd.args, color="#4285ff", ttl_ms=1200)
        item = dict(
            cmd_id=s.cmd_id,
            line=client_line(cmd),
            seq=frame.seq,
            frame_seq=frame.seq,
            mode=s.mode,
        )
        if point := target(cmd, frame):
            item["target"] = point
        if cmd.verb == "copy":
            # The picture is cut from the frame the model looked at, so it is
            # exactly what it asked for and nothing the client did not send.
            image = crop_png(frame, cmd.args)
            if image is None:
                return ExecResult(cmd, error="bad_command: nothing to copy in that region")
            item["image"] = image
        if cmd.verb in ELEMENT_REF_VERBS:
            if cmd.args.get("table") is None:
                return ExecResult(cmd, error="no element table")
            # The client resolves #N in this table and re-reads the element.
            item["element"] = dict(table=cmd.args["table"], n=cmd.args["el"])
            if cmd.args.get("ax_only"):
                # The line took the gate's fast path: no click or keys at the
                # element's centre if AX focus fails (ax_focus_failed).
                item["ax_only"] = True
        decided = s.clock.now()
        await s.label("Working")
        if self.stopping():
            # A stop or interrupt landed while the label went out: post nothing.
            return ExecResult(cmd, error=STOPPED_BEFORE_SEND)
        if cmd.verb != "release" and not self.releasing() and s.frame_hold(frame) is not None:
            # A hold can arrive during the gate, confirmation or label. Even
            # after recovery this line still belongs to its pre-hold frame.
            return ExecResult(cmd, error=s.held_message())
        s.sent_cmd_id = s.cmd_id
        reply = await s.request(s.cmd_id, "computer.commands", 30, cmds=[item])
        if not reply or reply.get("ok") is not True:
            return ExecResult(cmd, error=(reply or {}).get("error") or "no acknowledgement")
        if cmd.verb in MUTATING:
            acked = s.clock.now()
            s.note_first_action(cmd.verb, acked, reply.get("observed"))
            s.acted.append((acked, cmd.verb, cmd.raw))
            s.action_times.append(
                dict(
                    line=cmd.raw,
                    frame_t=frame.t,
                    decided_t=decided,
                    posted_t=client_to_session(reply.get("at"), s.ring.newest()),
                    acked_t=acked,
                )
            )
        if cmd.verb == "copy" and s.mode != "dry-run" and not self.clipboard_said:
            # The picture replaced whatever the user had copied: say so, once per task.
            self.clipboard_said = True
            await s.emit("say", text=CLIPBOARD_NOTICE)
        if cmd.verb == "scroll":  # "again" / "a little more" repeat it (instant.py)
            s.last_scroll = (s.clock.now(), cmd.args["dx"], cmd.args["dy"])
        at = reply.get("at")
        client_t = (
            float(at) if isinstance(at, (int, float)) and not isinstance(at, bool) and math.isfinite(at) else None
        )
        result = ExecResult(cmd, posted_t=s.clock.now(), posted_client_t=client_t)
        observed = reply.get("observed")
        if cmd.verb == "open" and isinstance(observed, dict) and observed.get("open") in OPEN_KINDS:
            result.opened_kind = observed["open"]
        if cmd.verb == "open" and isinstance(observed, dict) and observed.get("via") == "open-starting":
            result.opened_starting = True
        if cmd.verb == "type" and isinstance(observed, dict) and observed.get("typed") in ("seen", "differs", "unread"):
            result.typed = observed["typed"]
        if cmd.verb == "press" and isinstance(observed, dict) and isinstance(observed.get("copied"), bool):
            result.copied = observed["copied"]
        if cmd.verb == "open" and s.mode == "drive" and isinstance(observed, dict):
            display = observed.get("opened_app")
            if isinstance(display, str) and display.isprintable() and len(display) <= 256:
                result.opened_app = display
        return result


# Client refusals the planner can work around. Nothing was posted for any of
# them, so another turn is safe. A safety denial, a failed post or anything
# unknown still stops the task, and so does every refusal in Drive mode, where
# the real pointer and keyboard are in play.
# What a client's `observed.open` may say an `open` opened (docs/PROTOCOL.md).
# The user means the PC's own power, not a window or an app.
POWER_WORDS = frozenset(
    fold(w)
    for w in "طفي اطفي طفيه اطفئ اطفاء ايقاف التشغيل تشغيل السكون سكون نوم نومه اسبات الخروج خروج "
    "shutdown shut restart reboot sleep hibernate sign logout log off quick".split()
)
OPEN_KINDS = frozenset({"app", "folder", "url", "draft"})

RECOVERY_HINTS = {
    "no_target_app": 'no app is receiving input yet. Write open "App name" for the app you need, or click '
    "inside one of its windows first; system-wide shortcuts such as Spotlight do not work here.",
    "open_not_found": "no app or folder has that name on this computer. Use the exact app name, or do the job "
    "in an app that is already open.",
    "off_target_app": "this session is limited to one app, so another app or a folder cannot be opened. Do the "
    "task inside the shared app, or tell the user with say what you need them to share.",
    "element_disabled": "that element is disabled right now. Look at the screenshot for what must happen first.",
    "off_target_element": "that element is not in the app you are working in. Use the elements listed this turn.",
    "background_focus": "focusing that element would bring its app to the front, which Background mode never "
    "does. Click it by its position, or type into it with type #N; if it really needs focus, say so with say "
    "and ask the user to switch to Drive mode.",
}
# The client looked for an app, a window or a browser profile and did not act:
# several fit, or none. Nothing was posted, so these are safe in every mode.
CHOICE_ERRORS = ("choose_app", "choose_profile", "choose_window")
NOT_FOUND_ERRORS = ("open_not_found", "window_not_found", "window_unchanged")
RECOVERY_HINTS |= {
    "choose_app": "several apps fit. Unless the task already says which, ask the user with say, naming these "
    "choices, and write nothing else. Otherwise write open again with the exact name.",
    "choose_profile": "the browser has several profiles. Unless the task already says which, ask the user with "
    'say, naming these profiles, and write nothing else. Otherwise write open "Chrome profile NAME" with the '
    "exact name.",
    "choose_window": "several windows fit. Unless the task already says which, ask the user with say, naming "
    "them, and write nothing else. Otherwise write the window line again with the exact title.",
    "window_not_found": "no open window has that name. Look at the screenshot: it may be closed already, or "
    "have another name.",
    "window_unchanged": "the window did not change. Look at the screenshot for a question it may be asking, "
    "such as whether to save, and ask the user before answering that.",
}
RECOVERY_HINTS |= {
    "brightness": "this screen's brightness cannot be changed from Windows (an external screen). Tell the user to "
    "use the buttons on the screen itself.",
    "brightness_same": "Windows took the new brightness but the screen still says the old one. Say that it did not "
    "change this time. Never say that this screen does not support it.",
    "brightness_short": "the brightness changed but stopped short of the level asked for. Say so.",
    "volume": "Windows found no sound output it can set, or the output did not take the level. Tell the user so.",
    "taskbar_click": 'taskbar icons are never clicked: they look alike. Write open "Name" for an app, '
    'window volume "50" for the sound, press win+a for quick settings, win+n for notifications.',
    "files_undo": "File Explorer is in front, and undo there may take back an old move or delete. Only if the "
    "user asked to undo a change to their files, write window undo_files.",
    "files_missing": "nothing in that folder has that name, and nothing was moved. Look at the folder for its exact "
    "name, or ask the user. Never move another one.",
    "files_kept": "that is one of the user's own main folders (Desktop, Documents...), which is never deleted. "
    "Tell the user so.",
    "files_choose": "several things there have that name. Write the line again with the whole name and its ending.",
    "files_none": "no file is selected in the folder in front. If an earlier request already moved it, open the "
    "folder it went to and look there. Press the file once (press #N) so it is selected, then "
    "write the same line again.",
    "files_look": "File Explorer did not say what is selected. Look at the screen and write the same line once more; "
    "if it fails again, tell the user so. Never drag the file instead.",
    "files_same": "it was in the folder named here before this, and nothing was moved. If that is where the user wants "
    "it, tell them it is there already. If they named another folder, write the line again with that one.",
    "files_folder": "none of the user's folders has that name. Look for its exact name, or ask the user which folder. "
    "Never put the file somewhere else instead.",
    "files_failed": "Windows did not move it: it may be open in a program, large or protected. Look at the folder "
    "before you say anything about it, and never drag it instead.",
    "files_place": "that is no folder's name. Write one of the user's folders: Desktop, Downloads, Documents, Pictures, "
    'Music, Videos, one inside them ("Desktop/NAME"), or "Files/NAME" for a folder of that name wherever it is.',
    "radio_none": "this PC has no Bluetooth that Windows can switch. Tell the user so.",
    "radio": "Windows did not switch Bluetooth. Tell the user so.",
    "bin": "Windows did not empty the Recycle Bin. Tell the user so.",
    "recording_unseen": "the recording shortcut was pressed once and is not pressed again: a second press takes it "
    "back. Look for the recording box on the screen and say what you see. Windows records an app, not the desktop.",
    "recording_pick": "Windows' recorder is open and waits for the user: say with say that they mark the part of the "
    "screen to record and press Start, then stop. Press nothing yourself.",
    "icons": "Windows did not change the desktop icons. Tell the user so.",
    "bin_missing": "nothing in the Recycle Bin has that name, and nothing was changed. Tell the user so with say; "
    "never open the Recycle Bin to click in it.",
    "bin_choose": "several things in the Recycle Bin have that name. Tell the user to open the Recycle Bin and pick "
    "the one they want; restore nothing yourself.",
    "bin_failed": "Windows did not bring it back from the Recycle Bin. Tell the user so.",
    "save_app": "this program's Save as is not known. Bring the document to the front if it is not, else save it "
    "through the program's own menu, one step at a time, looking after each.",
    "save_exists": "a file with that name is there already and was not replaced. Tell the user with say, and ask for "
    "another name.",
    "save_folder": "a folder with that name is in that place, so a file of that name was not saved there. Did the "
    "user mean to save INTO that folder? Then write its name before the file's name: window save_as "
    '"Desktop/FOLDER/NAME". Else ask them with say for another name.',
    "save_unseen": "the program did not open its Save as window. Look at the screen for what is in the way.",
    "save_asks": "the file is not on the disk yet. Look at the screen: the program may be asking something, and the "
    "user answers that. Never say it was saved.",
    "field_no_text": "this field does not take text that way. Press it once, then write a plain type line.",
    "recording_none": "nothing is being recorded now, so nothing was stopped. Tell the user so.",
    "recording_other": "Windows' Snipping Tool is open, and only its own Stop button ends its recording. Tell the user "
    "so. Never say that it was stopped.",
    "recording_failed": "the recording did not work and there is no video. Tell the user so.",
    "folder_exists": "something with that name is there already. Tell the user with say, and ask for another name.",
    "folder_name": "Windows takes no folder with that name. Tell the user with say, and ask for another name.",
}
# Refused by the client before anything was posted: safe in every mode too.
NOT_POSTED_ERRORS = (
    "taskbar_click", "brightness", "brightness_same", "brightness_short", "volume", "files_undo", "folder_exists", "folder_name",
    "files_missing", "files_choose", "files_kept", "files_none", "files_look", "files_same", "files_failed", "files_place", "radio", "radio_none", "bin", "recording_unseen", "recording_none",
    "recording_pick", "recording_other", "recording_failed", "files_folder", "icons", "bin_missing", "bin_choose", "bin_failed", "save_app", "save_exists", "save_folder", "save_unseen", "save_asks", "field_no_text",
)  # fmt: skip
ADDRESS_KEYS = frozenset(map(frozenset, (("control", "l"), ("control", "t"), ("option", "d"))))
MAX_AGAIN = 4  # copies of a step that already worked before the task stops
MAX_RECOVERIES = 2  # refusals in a row before the task stops
FOCUS_REPORT_LAG_S = 1.2  # a client.state this long after a focus move reflects it


def _cmd_serial(cmd_id) -> int:
    """c_000000000012 -> 12; 0 for anything else (no command run yet)."""
    if isinstance(cmd_id, str) and cmd_id.startswith("c_") and cmd_id[2:].isdigit() and len(cmd_id) <= 24:
        return int(cmd_id[2:])
    return 0


def recoverable(error, mode):
    """The planner hint for a client refusal it may recover from, else None."""
    if not isinstance(error, str):
        return None
    code = error.split(":")[0].strip()
    if mode not in ("background", "dry-run") and code not in (CHOICE_ERRORS + NOT_FOUND_ERRORS + NOT_POSTED_ERRORS):
        return None
    return RECOVERY_HINTS.get(code)


def client_reason(error: str) -> str:
    """A refusal for the planner: its code, and for a lookup the names the
    client found (app, window and profile names: untrusted text, one line)."""
    code = error.split(":")[0].strip()
    if code not in CHOICE_ERRORS + NOT_FOUND_ERRORS and not code.startswith("files_"):
        return code
    return " ".join("".join(c if c.isprintable() else " " for c in error).split())[:500]


def client_to_session(at, frame):
    """A client-clock time on the session clock, offset by the newest frame
    (its client timestamp vs when it reached the brain; on loopback the
    upload time, a few ms, is the error). None without both."""
    client_ts = frame.meta.get("client_ts") if frame is not None else None
    if not isinstance(at, (int, float)) or not isinstance(client_ts, (int, float)):
        return None
    return at + (frame.t - client_ts)


class SessionBrain(Brain):
    recording: Recording | None = None
    # The last line that was refused: (line, the client's error, the gate's reason).
    refused: tuple | None = None
    _recoveries = 0
    stops_on_refused_line = False  # _dispatch below stops or recovers on each line

    def __init__(self, *args, **kwargs):
        super().__init__(*args, **kwargs)
        self.refusals: list[Command] = []  # every refused line, for the report of the job
        self._owed: tuple[str, str] | None = None  # (action, what happened) of a refused step the task is about
        self._did: list[Command] = []  # what this turn ran, and it worked
        self._just_ran = ""  # the last line that worked, see _ran_already
        self._again = 0
        self._told_language = False
        self._deleted: list[str] = []  # what `window delete_files` put in the Recycle Bin in this job
        self._save_by_hand = False
        self._closed: list[str] = []  # the windows `window close "Name"` closed in this job
        self._choices: tuple[str, ...] = ()  # the client asked which one: these, and the user picks
        self._told_type_into = False
        self._planned = False  # a model writes the lines
        self._address = ""  # "bar": the browser's address bar was just asked for; "open": its link opened
        if isinstance(self.executor, WireSink):
            self.executor.stopping = self._stopping
            self.executor.releasing = lambda: self._releasing

    def frontmost_app(self):
        """The client's last report (client.state); None in Private mode when
        another app is in front, or before the first report."""
        name = self.executor.s.state.get("frontmost_app")
        return name if isinstance(name, str) else None

    def notes_app(self):
        """The target app when the session has one (input goes only there),
        else the app the client reports in front."""
        return self.executor.s.target_app or self.frontmost_app()

    def clicks_keep_app(self):
        """Keys go to the target's process whatever a click hits: Background
        mode with a target app, or Private capture (Drive posts keys to the
        target's pid there). In Drive with Screen capture, or without a
        target, keys follow the app in front or the app last pointed at, and a
        click on a covered part of a window moves them."""
        s = self.executor.s
        return bool(s.target_app) and (s.mode == "background" or bool(s.private_capture))

    async def front_bundle(self):
        """The bundle id the client reports for the app input goes to
        (client.state `frontmost_bundle`: in Private mode the target's, only
        while it is in front). Trusted only from a report whose focus was read
        after the last command this session sent finished (`after_cmd` is that
        command): an older one may name Notes while a scroll since sent keys
        to Slack (a move or scroll does not mark focus as moved). No report
        that fresh: None, and Return asks."""
        s = self.executor.s
        bundle = s.state.get("frontmost_bundle")
        if not isinstance(bundle, str) or len(bundle) > 255 or self.client_focus() is None:
            return None
        focus = s.state.get("ax_focus")
        if not isinstance(focus, dict) or _cmd_serial(focus.get("after_cmd")) != s.serial:
            return None
        return bundle

    def _note_focus_moved(self):
        # Kept on the session, not this brain: each task (and each Insert)
        # gets a new brain, and the client's report may predate any of them.
        super()._note_focus_moved()
        s = self.executor.s
        s.focus_moved_t = self._focus_moved_t
        s.focus_moved_serial = s.serial

    def client_focus(self):
        """The focused element of the target app (the frontmost app without
        one) from the client's last client.state `ax_focus`: {role, title,
        context?}, where context is the title and text of the dialog around
        it. Untrusted app text, read only by the safety gate.

        None when the report may predate the last line that moved focus.
        `after_cmd` names the last command the client had run when it started
        reading focus; a focus-moving line with a later id makes the report
        stale however recently it arrived (a slow read reports old focus).
        A report without `after_cmd` counts only before any line moved focus.
        Also, a report counts only once it arrived FOCUS_REPORT_LAG_S after
        that line ran."""
        s = self.executor.s
        if getattr(s, "state_t", 0.0) < getattr(s, "focus_moved_t", 0.0) + FOCUS_REPORT_LAG_S:
            return None
        f = s.state.get("ax_focus")
        if not isinstance(f, dict):
            return None
        after = _cmd_serial(f.get("after_cmd"))
        if after < getattr(s, "focus_moved_serial", 0) or after > s.serial:
            # Older than the last focus move, or naming a command this
            # session never sent (c_999999999999): not a report to trust.
            return None
        role, title, context = (_clean_text(f.get(k)) for k in ("role", "title", "context"))
        if not role:
            return None
        el = {"role": role[:64]}
        if title:
            el["title"] = title
        if context:
            el["dialog"] = context
        return el

    async def _dispatch(self, cmd, timing, frame, assessment=None, plan=None):
        if cmd.verb == "point" or self.refuses(cmd):
            # Not sent to the client: the pointer lane returns lines, and each
            # one comes back through this method (cmd id, gate, client ack).
            # Guide mode refuses acting lines before they get a command id.
            return await Brain._dispatch(self, cmd, timing, frame, assessment, plan)
        s = self.executor.s
        if self._planned and self.on_windows():
            if (link := self.typed_link(cmd)) is not None:
                # A web address: Windows opens it itself, in the user's
                # browser, and nothing is sent to anybody.
                if assessment:
                    assessment.cancel()
                cmd, assessment, plan = link, None, None
                self._address = "open"
            elif self._address == "open" and cmd.verb == "press" and cmd.args["keys"] == ["return"]:
                self._address = ""
                self._skip(cmd, timing, assessment, "the link is open already")
                return
            elif cmd.verb in MUTATING:
                keys = frozenset(cmd.args["keys"]) if cmd.verb == "press" else frozenset()
                if keys in ADDRESS_KEYS:
                    self._address = "bar"
                elif cmd.verb != "type":
                    # Return in the address bar goes to a page or searches: it
                    # sends nothing. Known only while a browser is in front.
                    bar = self._address == "bar" and keys == {"return"}
                    self.gate.address_line = bar and is_browser(self.frontmost_app())
                    if bar and self.gate.address_line and assessment is not None:
                        assessment.cancel()
                        assessment = plan = None
                    self._address = ""
            if self._ran_already(cmd, timing, assessment) or self._not_that_way(cmd, timing, assessment):
                return
        if (self.interrupted.is_set() or self.killswitch.stopped) and not self._releasing:
            self._not_run(cmd)
            if assessment:
                assessment.cancel()
            return
        if self.refuses_draw(cmd, timing, assessment):
            return  # over a limit or not drawable on this client: no command id, the run goes on
        if self.skips_past_stroke_limit(cmd, timing, assessment):
            return  # past this turn's mouse-drawing limit: no command id, the run goes on next turn
        if self.refuses_long_type(cmd, timing, assessment):
            return  # too long for Windows Drive: no command id, the model splits it next turn
        if not s.local:
            self.executor.held.keys = list(s.state.get("held", []))
        s.serial += 1
        s.cmd_id = f"c_{s.serial:012d}"
        # Where the line will act, so the overlay can fly there while the gate
        # decides (feedback only: nothing is posted before the gate allows it,
        # and a denied or stopped line never reaches the client).
        preview = target(cmd, frame) if cmd.verb in MUTATING and cmd.verb != "copy" and s.mode != "guide" else None
        cmd_id = s.cmd_id
        if preview:
            await s.emit("computer.safety.started", cmd_id=cmd_id, target=preview, frame_seq=frame.seq)
        else:
            await s.emit("computer.safety.started", cmd_id=cmd_id)
        try:
            await super()._dispatch(cmd, timing, frame, assessment, plan)
        finally:
            self.gate.address_line = False
            if preview and s.sent_cmd_id != cmd_id:
                # It showed where it would act but never went out (blocked,
                # declined, stale target, repeat guard, stopped): the client
                # takes the overlay back instead of leaving it on that target.
                with suppress(Exception):
                    await s.emit("computer.safety.finished", cmd_id=cmd_id, withdrawn=True)
        timing.extra["cmd_id"] = s.cmd_id
        await self.report(timing)
        if timing.extra.get("repeat_skipped") or timing.extra.get("skipped"):
            # The repeat guard skipped it, or a stop landed while it was gated
            # and it was never sent: the stop or interrupt already in force
            # decides what happens next.
            return
        error = timing.extra.get("error")
        if error and (cmd.verb in draw.ALL_DRAW_VERBS or cmd.verb in READS_ITS_FRAME):
            # A drawing the client could not show (over a password field, too
            # many on screen, drawing paused), or an inspect the client failed:
            # the model gets the feedback line, nothing was acted on, the run
            # goes on. Interrupting here dropped the turn's `done` (public #938).
            return
        if error or timing.extra.get("verdict") == "deny":
            _, _, reason = (self.confirmed[-1] if self.confirmed else "").rpartition(" (denied: ")
            self.refused = (cmd, str(error or ""), "" if error else reason)
            if str(error or "").startswith("save_app"):
                self._save_by_hand = True  # this program has no known Save as: its own menu is the way
            self.refusals.append(cmd)
            if (action := self._settles(cmd)) and not str(error).startswith("files_same"):
                self._owed = (action, f"{cmd.raw} did not run ({client_reason(str(error or 'not allowed'))})")
            self._done_summary = None
            # A previous click may have succeeded. Its screen cannot verify the refused step.
            self._refused_turn = True
            self.interrupt("command rejected")
            if error == "stale_target":
                if not await s.ring.wait_for(lambda f: f.seq > frame.seq, 5):
                    self.killswitch.trigger("no fresh frame")
            elif (hint := recoverable(error, s.mode)) and self._recoveries < MAX_RECOVERIES:
                if str(error).split(":")[0].strip() in CHOICE_ERRORS:
                    self._choices = (
                        cmd.verb,
                        *(x.strip() for x in str(error).rpartition(":")[2].split("|") if x.strip()),
                    )
                # The client refused the line and posted nothing: tell the
                # planner why and let it try another way on the next turn.
                self._recoveries += 1
                self.feedback.append(f"{cmd.raw} did not run ({client_reason(error)}): {hint}")
            else:
                self.killswitch.trigger("command failed or denied")
        elif cmd.verb == "note":
            await s.publish_tasks()
        elif cmd.verb in MUTATING:
            self._just_ran = self._once(cmd)
            if cmd.verb == "press" and "printscreen" in cmd.args["keys"]:
                s.last_picture = (s.clock.now(),)
            self._recoveries = 0
            self._did.append(cmd)
            if cmd.verb == "window" and cmd.args.get("action") == "delete_files":
                self._deleted.append(str(cmd.args.get("text") or "").rpartition("/")[2].strip().lower())
            if cmd.verb == "window" and cmd.args.get("action") == "close" and cmd.args.get("text"):
                self._closed.append(str(cmd.args["text"]).strip().lower())
            if self._owed is not None and self._makes_up_for(cmd, self._owed[0]):
                self._owed = None
            if self.recording is not None and timing.extra.get("verdict") in ("allow", "confirm"):
                hit = None
                if cmd.verb in COORD_VERBS:
                    x, y = ("x1", "y1") if cmd.verb == "drag" else ("x", "y")
                    hit = self._hit(cmd.args[x], cmd.args[y])
                self.recording.acknowledge(cmd, hit)

    @staticmethod
    def _settles(cmd) -> str:
        """The action of a line whose result is what a task is about: when it
        fails, nothing else on the screen shows that."""
        action = cmd.args.get("action") if cmd.verb == "window" else ""
        return action if action in (*FILE_ACTIONS, "delete_files", "save_as", "record_start", "record_stop") else ""

    def _makes_up_for(self, cmd, action) -> bool:
        """May this line, which worked, have done what the refused one did not?"""
        if self._settles(cmd):
            return self._settles(cmd) == action
        if action in FILE_ACTIONS:
            return cmd.verb == "press" and {"control", "v"} <= set(cmd.args["keys"])
        return action == "save_as" and cmd.verb in ("press", "el_press", "click")

    def _owes(self):
        return self._owed[1] if self._owed is not None and self.on_windows() else None

    def _finished_by(self):
        did, self._did = self._did, []
        if not did or did[-1].verb != "window" or self._owed is not None or not self._planned or not self.on_windows():
            return None
        if not finishes(self.task, did[-1].args["action"]):
            return None
        ar = any(is_arabic(w) for w in self.task.split())
        return f"{'تم' if ar else 'Done:'} {speak.step(did[-1], ar)}"

    def on_windows(self) -> bool:
        """The user's own PC, not a session bound to one app."""
        check = getattr(self.executor.s, "fast_windows", None)
        return bool(check and check())

    @staticmethod
    def _once(cmd) -> str:
        """The line, when running it a second time right after it worked can
        only be a slip: a second screenshot, the same thing opened again."""
        if cmd.verb == "open" or cmd.verb == "press" and "printscreen" in cmd.args["keys"]:
            return cmd.raw
        return ""

    def _ran_already(self, cmd, timing, assessment) -> bool:
        """A weaker model took the same screenshot three times and never got
        to the other parts of the request. The second copy does not run, and
        the model is told to go on with the next part."""
        line = self._once(cmd)
        if not line or line != self._just_ran or self._stopping():
            return False
        self._again += 1
        self._skip(cmd, timing, assessment, "it already ran and worked")
        self.feedback.append(
            f"{cmd.raw} already ran and worked, so it was not run again. Go on with the next part of the task, "
            "or write done if nothing is left."
        )
        if self._again > MAX_AGAIN:
            self.refused = (cmd, "", "")
            self.killswitch.trigger("the same step over and over")
        return True

    def _heard_address(self, text: str) -> str | None:
        """A mail address in `text` that no written source holds: not typed
        by the user in this session, not kept in «ذاكرتي», not on the screen."""
        found = mail.ADDRESS.findall(unquote(text))
        if not found:
            return None
        s = self.executor.s
        people = s.mail_people() if hasattr(s, "mail_people") else None
        if people is None:
            return None
        table = self.elements.latest if self.elements is not None else None
        seen = (
            " ".join(str(v) for e in table.elements.values() for v in e.values()).lower() if table is not None else ""
        )
        return next((a for a in found if not people.trusts(a) and a.lower() not in seen), None)

    def _better_way(self, cmd) -> str | None:
        """Why this line is surely not what the user asked for, and what is;
        None for every other line."""
        words = clean(self.task).folded
        if cmd.verb == "say" and not self._told_language:
            # 0.9.11: a weak model answered an Arabic request in English, and
            # the voice read it out. Asked once; a second English line is kept
            # (an answer in the wrong language is better than none). Never a
            # `done`: asking for that again is one more turn in which a weak
            # model acts again (tests/test_live_0910.py).
            text = str(cmd.args.get("text") or "")
            if is_arabic(self.task) and not is_arabic(text) and len(re.findall(r"[A-Za-z]{2,}", text)) >= 4:
                self._told_language = True
                return "the user speaks Arabic. Write the same line again with its words in Arabic"
        if cmd.verb == "window" and cmd.args.get("action") == "delete_files":
            # 0.9.14: "احذف مجلد جديد" deleted that folder, then the model wrote
            # the line again, and then for a folder with another name, which
            # went to the Recycle Bin after the user's yes. Only a name the
            # user said is deleted, and each one once.
            name = str(cmd.args.get("text") or "").rpartition("/")[2].strip()
            if name.lower() in self._deleted:
                return (
                    f"{name} is already in the Recycle Bin: the delete worked. Delete nothing else. If that was "
                    "all the user asked for, write done"
                )
            # "التقرير.docx" for "ملف التقرير" is the name they said; the
            # ending and the "ال" are not part of what is compared.
            wanted = {named.stem(x) for x in clean(re.sub(r"\.[A-Za-z0-9]{1,5}$", "", name)).folded}
            if not wanted or not wanted <= {named.stem(x) for x in words}:
                return (
                    f'the user did not say "{name}": only a file or folder they named themselves is deleted, by '
                    "that exact name. If the one they named is gone or cannot be found, tell them so with done, "
                    "and delete nothing else"
                )
        if cmd.verb == "window" and cmd.args.get("action") == "close" and cmd.args.get("text") and self._closed:
            # 0.9.14 live test: "close the prompter" closed it, and then a
            # second window nobody named. After one window is closed, another
            # is closed only when the user named it too.
            name = str(cmd.args["text"]).strip()
            wanted = {named.stem(x) for x in clean(name).folded}
            said = wanted and wanted <= {named.stem(x) for x in words}
            if not said and name.lower() not in self._closed and name.lower() not in windows_named(self.task):
                return (
                    f'the window the user asked for is closed, and they did not name "{name}": close no other '
                    "window. If that was all they asked for, write done"
                )
        if cmd.verb == "press":
            keys = set(cmd.args["keys"])
            if keys == {"cmd", "x"} and not POWER_WORDS & set(words):
                return (
                    "a letter in that menu can shut the PC down or put it to sleep, and the user did not ask for that. "
                    "Do it another way; if it is not clear what the user wants, ask with say"
                )
            if keys == {"cmd", "d"}:
                # 0.9.11: the desktop was shown, then a second win+d two turns
                # later brought every window back.
                return (
                    "it is a switch: a second press brings every window back. Write window desktop to show the "
                    "desktop (asking twice changes nothing), or window restore_all to bring the windows back"
                )
            if keys & {"forwarddelete", "delete"} and (said := set(words)) & named.DELETE_WORDS:
                # 0.9.12: "delete the folder Trip" became a Delete key on
                # whatever was selected, four times, each with the user's yes.
                if named.deletes(clean(self.task)) or (said & named.FILE_WORDS and not said & named.THIS_WORDS):
                    return (
                        "a key deletes whatever is selected now, which may not be what the user named. Write window "
                        'delete_files "Desktop/NAME" with the name they said ("Files/NAME" when they did not say '
                        "where it is): Windows finds it, asks the user once, and checks that it is gone"
                    )
                if "shift" in keys and "forwarddelete" in keys and said & named.FILE_WORDS:
                    return (
                        "shift+delete destroys the file for good. Write press delete: it goes to the Recycle Bin, "
                        "where the user can still get it back"
                    )
            if (
                (keys == {"f12"} or keys == {"control", "shift", "s"})
                and SAVES.search(self.task)
                and not self._save_by_hand
                and self.on_windows()
            ):
                # 0.9.14 live test: F12 in Word, then a whole path typed by
                # hand and Return, twice; one copy went to Downloads unasked.
                return (
                    "that opens the Save as window, where a path typed by hand ends in the wrong folder. Write one "
                    'line instead: window save_as "Desktop/FOLDER/NAME" (the folder the user said, then the name; '
                    "no ending). It opens the window itself, writes the place, and checks that the file is there. "
                    "When it answered that the file is not there, look at the screen and tell the user what the "
                    "program asks; never press this key again"
                )
            if keys == {"cmd", "shift", "r"}:
                return (
                    "that only opens a tool where the user has to mark an area and press Start. Write window "
                    "record_start: it records the whole screen by itself, and window record_stop ends it"
                )
            if keys == {"cmd", "option", "r"}:
                return (
                    "it is a switch: a second press stops the recording. Write window record_start to begin, or "
                    "window record_stop to end; both check what Windows does"
                )
            if "printscreen" in keys and self.executor.s.has_picture() and files.sends_picture(words):
                return (
                    "the user wants the picture that was taken already, not a new one. It is on the clipboard: open the "
                    "app it goes to, press its message box, then press ctrl+v and look that the picture is there"
                )
        if self._choices and cmd.verb == self._choices[0] and (name := str(cmd.args.get("text") or "")):
            # 0.9.12: three profiles fit the name, the client said so twice,
            # and the model then opened "(Default)" by itself.
            said = set(words)
            picked = next((c for c in self._choices[1:] if fold(c) in fold(name)), None)
            if picked is None or not {fold(x) for x in re.findall(r"\w+", picked)} <= said:
                return (
                    "several fit and the user did not say which, so the choice is theirs, never yours. Ask them with "
                    "say, naming the choices as they were given, and write nothing else"
                )
        if cmd.verb in ("open", "type") and (heard := self._heard_address(str(cmd.args.get("text") or ""))):
            # 0.9.13: the voice model spelled an address out of a name it
            # heard, and it was filled in as the receiver.
            return (
                f"nobody wrote the address {heard}: it is not in what the user typed, not in their memory and not on "
                "the screen, so it may be misheard or made up. Never fill it in. Open the message without a receiver "
                "and tell the user with say to type the address themselves"
            )
        if cmd.verb == "open":
            name = str(cmd.args["text"])
            if (whole := longer_name(words, name)) is not None:
                return f'the user said {whole}, which is another program than {name}. Write the line with "{whole}"'
            if files.in_store(words) and "store" not in name.lower():
                return (
                    'the user asked for it in the Microsoft Store. Write open "Microsoft Store search NAME" with the '
                    "app's name: it opens the Store on that search"
                )
            if re.match(r"https?://", name) and (browser := named_browser(words)):
                return (
                    f"a plain link opens in the default browser, and the user said {browser}. Write "
                    f'open "{browser} search WORDS" to look something up, or open "{browser} link https://..." for a page'
                )
            if files.is_browser(name) and not files.about_the_web(words):
                return (
                    "the user did not ask for a browser, and an empty one shows nothing. For a web page write open "
                    '"https://..."; for a setting or an app, open it by its own name; else ask the user with say'
                )
        if (
            cmd.verb == "type"
            and "\n" in cmd.args["text"].strip()
            and not self._told_type_into
            and self.elements is not None
            and (table := self.elements.latest) is not None
            and (pages := [n for n, e in table.elements.items() if e.get("role") == "document"])
        ):
            self._told_type_into = True
            return (
                f"text of several lines is written into its document or field by number, all at once: type #{pages[0]} "
                '"..." if that is the one. Only if it is refused, write the plain type line'
            )
        if cmd.verb == "window" and (whole := longer_name(words, str(cmd.args.get("text") or ""))) is not None:
            return f'the user said {whole}, which is another program. Write the line with "{whole}"'
        if cmd.verb == "window" and cmd.args.get("action") in FILE_ACTIONS:
            if (put := named.moves(clean(self.task))) is not None:
                what, _, to = put[1].rpartition(" > ")
                line = str(cmd.args["text"])
                if what and " > " not in line:
                    # Whatever is selected may be something else.
                    return (
                        f'the user named what to move. Write window {put[0]} "{put[1]}", with its exact '
                        "name as you see it there: that one is moved, and nothing else"
                    )
                if not named.same_folder(to, line.rpartition(" > ")[2]):
                    # Moved to where it was already, and called done (0.9.9).
                    return f'the user said where it goes: "{to}". Write that folder in the line'
        if cmd.verb == "drag" and files.moves_files(words) and not {"اسحب", "drag"} & set(words):
            return (
                "a drag drops a file wherever it lands. Select the file with one press, then write window move_files "
                '"Desktop" or window copy_files "Desktop" (Downloads, Documents, Pictures, Music and Videos too)'
            )
        el = command_element(cmd) if cmd.verb == "el_press" else None
        if (radio := files.bluetooth(words)) is not None and cmd.verb in ("el_press", "click", "double"):
            # A switch pressed again goes back: it went on, off and on (0.9.9).
            return f"a second press of a switch turns it back. Write window {radio[0]}: it reads what it is first"
        if cmd.verb == "window" and cmd.args.get("action") == "volume" and str(cmd.args["text"]) == "0":
            if (m := match_fast(self.task)[0]) is not None and m.lines == ("window mute",):
                return "the user asked to mute, and at zero the old level is lost. Write window mute"
        if el and el.get("role") == "button" and buttons.wrong(words, element_names(el)):
            table = self.elements.latest if self.elements is not None else None
            names = {n: element_names(e) for n, e in table.elements.items()} if table is not None else {}
            n = buttons.right(words, names)
            return f"it is {element_describe(el)}, not the button the user asked for" + (
                f". That one is #{n}"
                if n is not None
                else ". No such button is listed: a Send button often shows only once something is written, and in a "
                "message box with text press return sends it"
            )
        return None

    def _not_that_way(self, cmd, timing, assessment) -> bool:
        """A line that would do something else than what was asked does not
        run; the model is told why and the rest of its turn is dropped."""
        if self._stopping() or (why := self._better_way(cmd)) is None:
            return False
        self._skip(cmd, timing, assessment, "not what was asked")
        self.feedback.append(f"{cmd.raw} was not run: {why}.")
        self._done_summary = None
        self._refused_turn = True
        self.interrupt("command rejected")
        self._again += 1
        if self._again > MAX_AGAIN:
            self.refused = (cmd, "", "")
            self.killswitch.trigger("the same step over and over")
        return True

    def _skip(self, cmd, timing, assessment, why) -> None:
        """Not sent to the client, and nobody is asked about it."""
        if assessment is not None:
            assessment.cancel()
        self._not_run(cmd)
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["skipped"] = True
        self.confirmed.append(f"{cmd.raw} (skipped: {why})")
        self._finish_timing(timing)

    def typed_link(self, cmd):
        """`type "https://..."` with its Return, or typed into the address
        bar just asked for, as `open "https://..."`; else None."""
        if cmd.verb != "type":
            return None
        text = cmd.args["text"]
        if not re.fullmatch(r"https?://[^\s\"<>]+[\r\n]*", text) or not (text[-1] in "\r\n" or self._address == "bar"):
            return None
        link = parse_line(f"open {quote(text.strip())}")
        return link if isinstance(link, Command) else None

    def refuses_long_type(self, cmd, timing, assessment) -> bool:
        """A Windows Drive `type` line over WINDOWS_DRIVE_TYPE_CHARS is refused
        before it gets a command id or reaches the gate. The rest of the turn
        is skipped (a Return after it must not submit half a text) and the
        model is told to split the line; refused too often in a row, the task
        stops, as for a client refusal."""
        s = self.executor.s
        why = type_too_long(cmd, s.mode, s.platform)
        if why is None:
            return False
        self._not_run(cmd)
        if assessment is not None:
            assessment.cancel()
        timing.dispatched_t = self.clock.now()
        timing.extra["verdict"] = "deny"
        timing.extra["type_too_long"] = True
        self.confirmed.append(f"type ({len(cmd.args['text'])} characters) (refused: too long for Windows Drive)")
        self.print(f"  REFUSED type of {len(cmd.args['text'])} characters: over {WINDOWS_DRIVE_TYPE_CHARS}")
        self._log("type_too_long", chars=len(cmd.args["text"]))
        self._finish_timing(timing)
        self._done_summary = None
        self._refused_turn = True
        self.interrupt("command rejected")
        if self._recoveries < MAX_RECOVERIES:
            self._recoveries += 1
            self.feedback.append(why)
        else:
            self.killswitch.trigger("command failed or denied")
        return True

    async def report(self, timing):
        cmd_id = timing.extra.get("cmd_id")
        if cmd_id is None:
            # Refused in the brain before it got a command id (a system
            # shortcut in Background mode, guide mode, a drawing past its
            # limit): the client never ran it, so there is nothing to time.
            # Outside dry-run such a line still gets an app-response watcher,
            # and report_updates used to crash the task here (public #1226).
            return
        c = timing.clocks()
        await self.executor.s.emit(
            "clock.report",
            cmd_id=cmd_id,
            obs=c["observation"],
            net=c["transport"],
            inf=c["inference"],
            line=c["line"],
            disp=c["dispatch"],
            app=c["app_response"],
            fb=c["feedback"],
        )

    async def report_updates(self):
        """Re-send clocks that gained app response or feedback since."""
        for t in self.timings:
            if t.app_response_t is not None and t.extra.get("reported") != (
                t.app_response_t,
                t.feedback_t,
            ):
                await self.report(t)
                t.extra["reported"] = (t.app_response_t, t.feedback_t)

    async def _turn(self, turn):
        result = await super()._turn(turn)
        await self.report_updates()
        return result

    async def run(self, task):
        self._planned = True
        result = await super().run(task)
        await self.report_updates()
        return result

    async def raw(self, lines):
        frame = self.ring.newest()
        if not frame or not lines:
            raise ValueError("need a frame and at least one command")
        # The table read for this frame, as a planner turn waits for it
        # (BrainLoop._turn): the client sends it just after the frame.
        table = await self.elements.wait_for(frame.seq, frame.width, frame.height) if self.elements else None
        commands = [parse_line(line, width=frame.width, height=frame.height, elements=table) for line in lines]
        if any(not isinstance(c, Command) or "\n" in line or "\r" in line for c, line in zip(commands, lines)):
            raise ValueError("invalid command batch")
        self.task = "Direct commands"
        # Keys an earlier act holds down turn these lines into chords, as in a turn.
        self._planned_held = set(self.gate.held)
        with self.acting():
            try:
                for i, cmd in enumerate(commands, 1):
                    if self.elements:
                        # The gate names what a pixel click lands on from this
                        # table (`_plan`, then the name and dialog floors). A
                        # direct command has no task words for the offline
                        # decider to score, so without it a click on Send ran
                        # as an ordinary click (public #1573). Each line reads
                        # the table for the newest frame: an earlier line of
                        # the batch may have opened a dialog.
                        newest = self.ring.newest() or frame
                        self.table = await self.elements.wait_for(newest.seq, frame.width, frame.height)
                    t = self.clock.now()
                    await self._dispatch(cmd, ActionTiming(1, i, cmd.raw, frame.t, t, t, t, t), frame)
                    last = self.timings[-1].extra
                    if self.interrupted.is_set() or last["verdict"] == "deny" and not last.get("soft"):
                        break
            finally:
                # MCP act, Live act and Insert end here, and the caller then goes
                # back to Listening: never leave the mouse button down.
                await self._let_go_bounded("direct commands ended")
        return self.confirmed

    async def _release_after_stalled_move(self):
        """The move back stalled: send `release mouse` without waiting for
        its acknowledgement. The client runs lines in order, so the button
        goes up after the move, where it went down."""
        s = self.executor.s
        frame = self.ring.newest()
        if s.local or frame is None:
            return
        s.serial += 1
        s.cmd_id = f"c_{s.serial:012d}"
        item = dict(cmd_id=s.cmd_id, line="release mouse", seq=frame.seq, frame_seq=frame.seq, mode=s.mode)
        await s.emit("computer.commands", cmds=[item])
