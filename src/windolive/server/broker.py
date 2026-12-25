"""The one door between everything that asks and what runs.

Speech, typed words, a lesson run by its name, another program (MCP), the
timers, a stop, and what the app keeps by itself (settings, a lesson being
shown, "it got me wrong") are all known here. For each request the broker
holds one record: who asked, the exact command it came down to, and its
state. It answers four questions, always from those records:

- Is this request here already, in the same or in other words? (`twin`)
- Did the same thing just fail as often as it may be tried? (`worn_out`)
- Is the app waiting for the user's own yes on the screen? (`consent`)
- May the voice say that something was done? (`backs`)

The queue (queue_session.py) keeps the order and `Job` (job.py) keeps the
steps; the broker never runs anything. It lives as long as the brain
process, because the app opens a new session for every typed request.
Everything here is in memory only.
"""

from __future__ import annotations

import re
import time
from collections import deque
from dataclasses import dataclass, field

from .. import fast
from ..commands import FOLDER_IN_FRONT, Command, parse_line
from ..fast import speak
from .job import Job

# Where a request comes from.
VOICE, TYPED, SPOKEN, LESSON, MCP, TIMER = "voice", "typed", "spoken", "lesson", "mcp", "timer"
# What the app only keeps, or does itself; told through the control channel.
ENTRIES = frozenset({"settings", "teach_start", "teach_end", "lesson_saved", "missed"})

# The states of a request.
WAITING, RUNNING, CONSENT = "waiting", "running", "consent"
DONE, UNCHECKED, FAILED, ASKED = "done", "unchecked", "failed", "asked"
STOPPED, WITHDRAWN = "stopped", "withdrawn"
PREVIEW = "preview"  # real control is off, or Guide: the steps were only shown
OPEN = frozenset({WAITING, RUNNING, CONSENT})

KEPT = 64
# The same command this soon after it was done is the same wish said again
# ("افتح سطح المكتب", "أظهر سطح المكتب"), not a new one.
JUST_S = 4.0
# Tried once and twice more; then it stops and says why. Forgotten after a while.
MAX_TRIES = 3
TRIES_S = 180.0
CLOCK_S = 60.0  # a time the code read is right to say for this long
BACKED_S = 600.0  # the voice may still speak of a result this old
SLOW_S = 1.0  # a known command that takes longer is marked in the log
TEACH_MAX_S = 1800.0  # an app that died while teaching does not close the door for good

# `window` actions that set a state: a second one changes nothing. The rest
# (louder, brighter, the next window) are steps, and are meant to repeat.
_SETS = frozenset(
    "desktop maximize minimize restore front close left right hide_icons show_icons mute unmute record_start "
    "record_stop settings lessons memory problems bluetooth_on bluetooth_off empty_bin show_moved".split()
)
_LEVELS = frozenset({"volume", "brightness"})


def log(line: str) -> None:
    from .session import log as session_log  # session imports this module

    session_log(line)


def fingerprint(lines) -> tuple[str, ...]:
    """The exact command, when running it twice is the same as running it
    once; () when it is a step, types something, or is not known."""
    out = []
    for line in lines or ():
        cmd = parse_line(line)
        if not isinstance(cmd, Command):
            return ()
        text = str(cmd.args.get("text") or "").strip()
        if cmd.verb == "window":
            action = str(cmd.args.get("action") or "")
            level = action in _LEVELS and text[:1] not in ("+", "-")
            if action not in _SETS and not level:
                return ()
            if action == "close" and text in ("", FOLDER_IN_FRONT):
                return ()  # the window in front: another one each time
            out.append(f"window {action} {text.casefold()}".strip())
        elif cmd.verb == "open":
            out.append(f"open {text.casefold()}")
        elif cmd.verb != "wait":
            return ()
    return tuple(out)


@dataclass
class Request:
    n: int
    said: str
    source: str
    key: str = ""  # the words, without politeness and spelling
    print: tuple[str, ...] = ()  # the exact command (`fingerprint`)
    known: bool = False  # a direct command: no model is asked
    state: str = WAITING
    why: str = ""
    task: int | None = None
    asked_t: float = 0.0
    began_t: float | None = None
    ended_t: float | None = None
    did: frozenset[str] = field(default=frozenset())  # what the PC showed: save_as, open, close, type...
    steps: tuple[Command, ...] = ()  # the lines that worked, for a sentence about it

    def same(self, key: str, command: tuple[str, ...]) -> bool:
        return bool(command and command == self.print) or bool(key and key == self.key)


class Broker:
    def __init__(self, now=time.monotonic) -> None:
        self.now = now
        self.requests: deque[Request] = deque(maxlen=KEPT)
        self._n = 0
        self._teaching_t: float | None = None
        self.gave_time_t: float | None = None  # when the code last read the PC's clock for the user
        self.unsaid: str | None = None  # a job the connection cut: told to the next session

    # ------------------------------------------------------------ requests
    def add(self, said: str, source: str, command=(), known: bool = False) -> Request:
        self._n += 1
        r = Request(self._n, said, source, fast.key_of(said), tuple(command), known, asked_t=self.now())
        self.requests.append(r)
        return r

    def run(self, r: Request, task: int) -> None:
        r.state, r.task, r.began_t = RUNNING, task, self.now()

    def of_task(self, task: int | None) -> Request | None:
        if task is None:
            return None
        return next((r for r in reversed(self.requests) if r.task == task), None)

    def end(self, r: Request, state: str, why: str = "", job: Job | None = None, says: str = "") -> None:
        """`says`: the app's own answer, when the request was only that."""
        if r.state not in OPEN:
            return
        r.state, r.why, r.ended_t = state, " ".join(why.split())[:300], self.now()
        if job is not None:
            r.steps = tuple(s.cmd for s in job.worked())
            r.did = frozenset((s.action or s.cmd.verb) for s in job.worked() if s.proof in ("seen", ""))
        if says and (claim := claimed(says)) is not None:
            r.did |= _PROVES.get(claim, frozenset())
        took = r.ended_t - (r.began_t if r.began_t is not None else r.asked_t)
        slow = r.known and state == DONE and took > SLOW_S
        log(f"request {r.n} ({r.source}): {state} in {took:.1f} s" + (" SLOW for a direct command" if slow else ""))
        if state == UNCHECKED and job is not None:
            # Which step had no proof: what a check that is too careful needs.
            blind = [f"{s.cmd.verb} {s.action}".strip() + f"={s.proof}" for s in job.worked() if s.proof != "seen"]
            log(f"request {r.n}: could not confirm, no proof for: {', '.join(blind[-6:]) or 'the end of the job'}")

    def twin(self, said: str, command=(), source: str = VOICE) -> Request | None:
        """A request that is the same as this one and was done a moment ago.
        Typed after it was heard, it is a correction, not the same wish: a
        typed name or address counts where a heard one does not."""
        key, now = fast.key_of(said), self.now()
        for r in reversed(self.requests):
            if r.ended_t is None:
                continue
            if now - r.ended_t > JUST_S or r.state != DONE:
                return None  # something else came between: a new wish
            if command and r.print and r.source == source and r.same(key, tuple(command)):
                return r
            return None
        return None

    def worn_out(self, said: str, command=()) -> Request | None:
        """The last try, when the same request failed MAX_TRIES times."""
        key, now, tries, last = fast.key_of(said), self.now(), 0, None
        for r in reversed(self.requests):
            if r.ended_t is None or not r.same(key, tuple(command)):
                continue
            if r.state == DONE or now - r.ended_t > TRIES_S:
                break
            if r.state == FAILED:
                tries, last = tries + 1, last or r
        return last if tries >= MAX_TRIES else None

    @property
    def consent(self) -> Request | None:
        return next((r for r in reversed(self.requests) if r.state == CONSENT), None)

    def running(self) -> Request | None:
        return next((r for r in reversed(self.requests) if r.state in (RUNNING, CONSENT)), None)

    # ------------------------------------------------- what the app does itself
    def entry(self, kind: str) -> None:
        """Something the app keeps by itself. Only that it happened: never a
        setting's value, a key, or the words that were marked."""
        if kind not in ENTRIES:
            raise ValueError("unknown entry")
        if kind == "teach_start":
            self._teaching_t = self.now()
        elif kind == "teach_end":
            self._teaching_t = None
        log(f"entry: {kind}")

    @property
    def teaching(self) -> bool:
        return self._teaching_t is not None and self.now() - self._teaching_t < TEACH_MAX_S

    def kept(self, said: str) -> None:
        """The voice kept or dropped a fact in memory: done, and known to be."""
        r = self.add(said, VOICE)
        r.state, r.ended_t, r.did = DONE, self.now(), frozenset({"save_as", "forget"})

    # ---------------------------------------------------- what may be said
    def gave_time(self) -> None:
        """The code read the PC's clock for an answer, or for a correction:
        noted before the voice gets it, so its sentence is backed."""
        self.gave_time_t = self.now()

    def backs(self, claim: str, since: float) -> bool:
        """Is there a result behind the voice's `claim` (`claimed`)? `since`:
        when the user last spoke. The claim is about what was asked or ended
        since then; only when there is no such request, about an older one
        (0.9.18: a window closed minutes before backed "I closed it")."""
        now = self.now()
        ended = [r for r in self.requests if r.ended_t is not None and now - r.ended_t <= BACKED_S]
        if any(r.asked_t >= since for r in self.requests) or any(r.ended_t >= since for r in ended):
            ended = [r for r in ended if r.asked_t >= since or r.ended_t >= since]
        done = [r for r in ended if r.state == DONE]
        if claim == "clock":
            return self.gave_time_t is not None and now - self.gave_time_t <= CLOCK_S
        if claim == "busy":
            return any(r.state in (WAITING, RUNNING, CONSENT) for r in self.requests)
        if claim == "any":
            if not ended or ended[-1].state != DONE:
                return False
            return self.running() is None or ended[-1].ended_t >= since
        return any(r.did & _PROVES.get(claim, frozenset()) for r in done)

    def last_ended(self) -> Request | None:
        ended = [r for r in self.requests if r.ended_t is not None]
        return max(ended, key=lambda r: r.ended_t) if ended else None

    def stand(self, since: float = 0.0) -> str:
        """Where things are right now, in one word for the log: the state of
        what is open, else how the last request ended; "before " when that
        was before the user last spoke (`since`); "nothing" without any."""
        if self.consent is not None:
            return CONSENT
        if self.running() is not None:
            return RUNNING
        if any(r.state == WAITING for r in self.requests):
            return WAITING
        last = self.last_ended()
        if last is None:
            return "nothing"
        return last.state if last.ended_t >= since else f"before {last.state}"

    def standing(self, ar: bool, since: float = 0.0) -> str:
        """What is known right now, in the code's own words (`stand`). Work
        that ended is never called undone: "nothing was done" is said only
        when nothing ever was asked for here."""
        i = 0 if ar else 1
        stand = self.stand(since)
        state = stand.removeprefix("before ")
        if state in _STANDS:
            known = _STANDS[state][i]
            if state == DONE and (steps := speak.steps(self.last_ended().steps, ar)):
                known = f"{known[:-1]}: {('، ' if ar else ', ').join(steps)}."
        else:
            known = speak.NOTHING_DONE[i]
        return known if state == stand else f"{_BEFORE[i]} {known}"


_BEFORE = (
    "ما بدأ طلب جديد من بعد آخر كلامك. اللي قبله:",
    "No new request began since the user last spoke. The one before it:",
)
_STANDS = {
    CONSENT: ("فيه سؤال على الشاشة ينتظر ضغطتك: نعم أو لا.", "A question on the screen waits for your click."),
    RUNNING: ("لسه أشتغل عليه، ما خلص.", "Still working on it; it is not done."),
    WAITING: ("الطلب ينتظر دوره، وما بدأ.", "The request waits its turn and has not begun."),
    DONE: ("الطلب خلص.", "The request is done."),
    UNCHECKED: speak.UNPROVEN["unseen"],
    FAILED: ("ما ضبط الطلب.", "The request did not work."),
    ASKED: ("سألتك سؤال، وأنتظر جوابك.", "You were asked a question, and the answer is awaited."),
    STOPPED: ("الطلب توقف قبل ما يخلص.", "The request was stopped before it was finished."),
    WITHDRAWN: ("الطلب انسحب قبل ما يبدأ.", "The request was taken back before it began."),
    PREVIEW: (
        "عرضت الخطوات بس، وما ضغطت شي على الجهاز.",
        "The steps were only shown; nothing was pressed on the PC.",
    ),
}


# ----------------------------------------------- a claim that a thing was done

_PROVES = {
    "save": frozenset({"save_as", "forget"}),
    "open": frozenset({"open", "front", "restore", "new_folder"}),
    "close": frozenset({"close", "desktop", "minimize"}),
    "write": frozenset({"type", "el_type"}),
    "delete": frozenset({"delete_files", "empty_bin", "forget", "el_type", "type"}),
    # "send": nothing is ever sent by Windolive, so nothing backs it.
}
_CLAIMS = tuple(
    (kind, re.compile(rf"(?<!\w)(?:{words})(?!\w)", re.IGNORECASE))
    for kind, words in (
        ("send", r"تم (?:ال)?[إا]رسال\w*|[أا]?رسلت(?:ه|ها)?|انرسل\w*|sent it|(?:was|been|is) sent"),
        ("save", r"تم (?:ال)?حفظ\w*|انحفظ\w*|حفظت(?:ه|ها|لك)?|saved"),
        ("delete", r"تم (?:ال)?(?:حذف|مسح)\w*|انحذف\w*|انمسح\w*|حذفت(?:ه|ها)?|مسحت(?:ه|ها)?|deleted"),
        ("write", r"تم(?:ت)? (?:ال)?كتاب\w*|انكتب\w*|كتبت(?:ه|ها|لك)?|typed it|wrote it"),
        ("close", r"تم (?:ال)?[إا]غلاق\w*|سكرت(?:ه|ها)?|قفلت(?:ه|ها)?|تسكر(?:ت)?|انقفل\w*|closed"),
        ("open", r"تم (?:ال)?فتح\w*|انفتح\w*|فتحت(?:ه|ها|لك)?|opened"),
        ("any", r"تم|تمت|خلصت(?:ه|ها)?|انتهيت|بنجاح|done|all set|finished|completed|successfully"),
        (
            "busy",
            r"[أا]جهز(?:ه|ها|لك)?|[أا]شتغل عليه[ا]?|شغال عليه[ا]?|(?:قاعد|جالس) [أا]\w+|بانتظار\w*|جاري|"
            r"working on it|i'?m (?:searching|opening|writing|preparing|looking)",
        ),
    )
)
# "لسه أشتغل عليه" says that it is under way, as "أشتغل عليه" does: there
# "still" denies nothing (0.9.19: said 3 s after the request had ended).
_STILL = re.compile(r"(?<!\w)(?:لسه|لسا)(?!\w)")
# "ما تم", "لسه ما خلصت", "before it is done": no claim.
_NOT = re.compile(
    r"(?<!\w)(?:ما|مو|مب|مش|لم|لن|لا|لسه|لسا|إذا|اذا|لو|لما|لين|حتى|قبل|بعد ما|هل|not|never|no|if|when|until|once|"
    r"before|after|\w+n't|\w+n’t)(?!\w)",
    re.IGNORECASE,
)


_TIME_NOW = re.compile(
    r"الساع[ةه] (?:الحين|الآن|الان|دحين|حاليا)|(?:الحين|الآن|الان) الساع[ةه]|الوقت (?:الحين|الآن|الان|الحالي)|"
    r"(?:the|current) time is|it(?:'|’)?s (?:now|currently) \d|\d ?(?:am|pm) (?:right )?now|تاريخ اليوم|today(?:'|’)s date is",
    re.IGNORECASE,
)
_BARE_TIME = re.compile(
    r"^\W*(?:(?:طيب|تمام|أبشر|ابشر|ok|okay|sure)\W+)?"
    r"(?:الساع[ةه]|الوقت|اليوم|it(?:'|’)?s|it is|the time|today is)\s+(?!كم)[\w\d]",
    re.IGNORECASE,
)


def tells_time(text: str, asked: bool) -> bool:
    """Does `text` say what time or date it is NOW? `asked`: the user just
    asked that, so a bare "الساعة 12:58" is the answer to it. A time that
    belongs to something ("the flight is at 7:50") is not this."""
    for sentence in re.split(r"(?<=[.!?؟\n])\s*", text):
        if sentence.rstrip().endswith(("?", "؟")):
            continue
        m = _TIME_NOW.search(sentence) or (_BARE_TIME.match(sentence) if asked else None)
        if m and not _NOT.search(" ".join(sentence[: m.start()].split()[-4:])):
            return True
    return False


def claimed(text: str) -> str | None:
    """What `text` says was done (a key of `_PROVES`, "send" or "any"), or
    None. A denial, a condition or a question claims nothing."""
    for piece in re.split(r"[.!،,;؛:\n]+|(?<=[?؟])", text):
        if piece.rstrip().endswith(("?", "؟")):
            continue
        for kind, words in _CLAIMS:
            for m in words.finditer(piece):
                before = " ".join(piece[: m.start()].split()[-4:])
                if kind == "busy":
                    before = _STILL.sub("", before)
                if not _NOT.search(before):
                    return kind
    return None
