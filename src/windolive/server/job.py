"""One record per request, owned by the code.

What the user asked for in their own words, every line that was tried for it
and what the PC answered, what is still owed, and how it ended. The planner
model, the voice model and the pages read it; none of them decides what it
says. A request keeps one record through every brain that works on it (the
direct command, a second try, the planner that takes over).
"""

from __future__ import annotations

from dataclasses import dataclass, field, replace

from ..commands import MUTATING, Command
from ..fast.text import fold, words

OK = "ok"  # the client ran it and reported no error
FAILED = "failed"  # the client refused it or could not do it
DENIED = "denied"  # the safety gate or the user said no
REFUSED = "refused"  # the code did not send it: not what was asked, or a repeat
SKIPPED = "skipped"  # never sent: a stop, an interrupt or an earlier refusal

NEW_NAMES = 3  # controls nobody saw before: another page, another list
KEPT = 32  # records a session keeps, newest last


@dataclass(frozen=True)
class Step:
    cmd: Command
    state: str
    why: str = ""  # the client's error, the gate's reason, or why the code refused it
    proof: str = ""  # brain.loop SEEN, UNSEEN, DIFFERS or NOT_COPIED, for a line that ran
    by: int = 0  # which brain of the request ran it

    @property
    def action(self) -> str:
        """`window close "X"` -> "close"; "" for every other verb."""
        return str(self.cmd.args.get("action") or "") if self.cmd.verb == "window" else ""

    @property
    def target(self) -> str:
        """The name the line acts on, as written."""
        return str(self.cmd.args.get("text") or "")


# A window brought to the front, and a file's name that was looked up.
_SHOW_NOTHING = ("front", "latest_file")
_POINTS = frozenset({"click", "double", "el_press"})


def _makes_up(refused: Step, later: Step) -> bool:
    if later.cmd.raw == refused.cmd.raw:
        return True
    if refused.cmd.verb in _POINTS and later.cmd.verb in _POINTS:
        return True  # it was aimed at again
    if (refused.cmd.verb, refused.action) != (later.cmd.verb, later.action):
        return False
    if refused.cmd.verb not in ("open", "window"):
        return False
    a, b = ({fold(w) for w in words(s.target)} for s in (refused, later))
    return bool(a & b) if a else bool(refused.action)


@dataclass
class Job:
    id: int = 0  # the task's id; 0 for lines that belong to no task
    said: str = ""  # the request, in the words it came with
    steps: list[Step] = field(default_factory=list)
    # (action, what happened) of a refused step that the request is about.
    owed: tuple[str, str] | None = None
    # (verb, name, name, ...): the client asked which one, and the user picks.
    choices: tuple[str, ...] = ()
    # The client asked which one and the request names none: the code puts
    # the question (fast.choices.Choice), never the model.
    asking: object | None = None
    # A fixed command the planner says the request may mean: the code asks
    # "do you mean ...?" (fast.catalog.Action).
    near: object | None = None
    # The lines of fixed commands that ran because the model said the request
    # means them (Session.linked). Its words are not learned from that.
    linked: set[str] = field(default_factory=set)
    # What the request does not say and only the user can ("write": the text).
    # The code asks for it, and nothing is done until they say it.
    missing: str = ""
    # The newest file Windows found for this request: its name as the lines
    # write it, and its own time (`window latest_file`).
    found: tuple[str, float] | None = None
    # A sum written into the Calculator: its keys ("12*7"), and what the
    # display showed after them ("" when it could not be read).
    sum: str = ""
    display: str = ""
    # Is a long job getting somewhere? Everything it has brought so far (a page
    # or a window that opened, a control that was used, a field that holds
    # what the user said), and how many turns in a row brought nothing new.
    seen: set[str] = field(default_factory=set)
    filled: dict[str, str] = field(default_factory=dict)  # field -> what it holds, read from the page
    empty: list[str] = field(default_factory=list)  # the named fields the page still shows empty
    still: int = 0
    paused: str = ""  # it stopped by itself and can go on: "still" or "long" (fast/speak.py)
    placed: bool = False  # the model was told once where this request works (fast/place.py)
    read: set[str] = field(default_factory=set)  # the numbers the web pages of this request showed, as text
    page_unread: bool = False  # the person was told that a page could only be seen, not read
    writing: str = ""  # the template of this request (writing.py), "" when nothing is written
    mail: object | None = None  # the message a model wrote that is open now (fast.mail.New)
    mail_told: bool = False  # the person heard about it; a job that goes on does not say it again
    look: str = ""  # what the person has to look at before they send it: it did not match their words
    just_ran: str = ""  # the last line that worked, when a second copy can only be a slip
    outcome: str = ""  # "" while it runs; then how it ended (done, asked, stopped, ...)
    summary: str = ""
    brains: int = 0  # how many brains have worked on it

    def joined(self) -> int:
        """A brain starts on this request: its number in the record."""
        self.brains += 1
        return self.brains

    def add(self, cmd: Command, state: str, why: str = "", proof: str = "", by: int = 0) -> Step:
        step = Step(cmd, state, why, proof, by)
        self.steps.append(step)
        return step

    def worked(self, by: int | None = None, since: int = 0) -> list[Step]:
        """The lines that ran, in order: of the whole request or of one
        brain, from step `since` on."""
        return [s for s in self.steps[since:] if s.state == OK and by in (None, s.by)]

    def refusals(self, by: int | None = None) -> list[Step]:
        """The lines the client or the gate turned down."""
        return [s for s in self.steps if s.state in (FAILED, DENIED) and by in (None, s.by)]

    def never_done(self, by: int | None = None) -> list[Command]:
        """The refused lines that nothing made up for: the same line, or the
        same act on the same thing by another of its names, did not work
        later (0.9.18: closed at the second try, and "it was not closed")."""
        left = []
        for i, s in enumerate(self.steps):
            if s.state in (FAILED, DENIED) and by in (None, s.by):
                if not any(t.state == OK and _makes_up(s, t) for t in self.steps[i + 1 :]):
                    left.append(s.cmd)
        return left

    def last_refusal(self, by: int | None = None) -> Step | None:
        """The newest line that did not run because the client, the gate or
        the code's own repeat guard said no."""
        return next(
            (s for s in reversed(self.steps) if s.state in (FAILED, DENIED, REFUSED) and by in (None, s.by)), None
        )

    def proved(self, step: Step) -> Step:
        """The code itself read the result of this line, and it is right."""
        at = next(i for i, s in enumerate(self.steps) if s is step)
        self.steps[at] = replace(step, proof="seen")
        return self.steps[at]

    def done_on(self, action: str) -> list[str]:
        """The names a `window ACTION "NAME"` line worked on, in order."""
        return [s.target for s in self.steps if s.state == OK and s.action == action and s.target]

    def acted(self) -> list[Step]:
        """The lines that did something on the PC; a note, or a tick in
        Windolive's own list, is none."""
        return [s for s in self.worked() if s.cmd.verb in MUTATING - {"note"} and s.action != "latest_file"]

    def shown_done(self, parts: int = 1, saves: bool = False) -> bool:
        """Does the record itself show that the request was done? `parts`:
        how many jobs its words hold; `saves`: they ask for a file to be
        saved. The last thing that was done has to be one the PC checked;
        keys and clicks are not, and a window brought to the front, a wait or
        words on the screen show nothing about the request."""
        did = [
            s for s in self.worked() if s.cmd.verb in MUTATING - {"copy", "scroll"} and s.action not in _SHOW_NOTHING
        ]
        if len(did) < max(1, parts) or self.owed is not None or self.missing:
            return False
        if saves and not any(s.action == "save_as" for s in did):
            return False
        return did[-1].proof == "seen"  # brain.loop SEEN

    def note_progress(self, brought: set[str], names: set[str], counts: bool = True) -> bool:
        """After a turn: did it bring anything new? `brought`: what counts by
        itself; `names`: the controls on the screen, new when several are (one
        is a counter or an advert). `counts` False: the user interrupted that
        turn, so it says nothing about the job."""
        new = bool(brought - self.seen) or len(names - self.seen) >= NEW_NAMES
        self.seen |= brought | names
        self.still = 0 if new else self.still + int(counts)
        return new

    def end(self, outcome: str, summary: str = "") -> None:
        self.outcome, self.summary = outcome, summary


class Jobs:
    """The records of a session's latest requests, by task id."""

    def __init__(self) -> None:
        self._by_id: dict[int, Job] = {}

    def of(self, task_id: int, said: str = "") -> Job:
        job = self._by_id.get(task_id)
        if job is None:
            job = self._by_id[task_id] = Job(task_id, said)
            while len(self._by_id) > KEPT:
                self._by_id.pop(next(iter(self._by_id)))
        return job

    def go_on(self, task_id: int, job: Job) -> Job:
        """The same job under the task that continues it."""
        job.id, job.outcome, job.summary, job.still, job.paused = task_id, "", "", 0, ""
        self._by_id[task_id] = job
        return job

    def get(self, task_id: int) -> Job | None:
        return self._by_id.get(task_id)
