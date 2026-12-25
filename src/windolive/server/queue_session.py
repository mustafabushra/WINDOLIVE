"""Requests that wait their turn.

A request made while another one runs used to be refused ("busy") or, by
voice, to replace the running job. With the `queue` capability it waits:
requests run one after another, in the order they were made, and the app
shows what is next (`queue.updated`).

The rules, in the order `ask` applies them while a job runs:

- "stop" (the word, Esc twice, the user taking the mouse, the "got me
  wrong" button) stops the job and empties the queue: `Session.stop`.
- "undo" stops the running job at once and nothing else. Which older
  command it could mean is a guess while a job runs, and an undo is never
  guessed. What waits stays.
- "forget the rest" empties the queue; the running job goes on.
- The volume and the screen's brightness touch nothing a job uses, so they
  are set at once, beside the job (`_beside`): one native line, sent under
  an id of its own so the job's own commands and acknowledgements are not
  disturbed.
- The same words as the running request, or as one that waits, are not
  added twice; nor is the same exact command in other words.
- "cancel the search" takes that one waiting request back.
- Anything else waits.

A job that ends with a question to the user holds the queue for a while:
the next request is probably the answer, and it runs first.

A client without the capability gets the old behaviour, unchanged.
"""

from __future__ import annotations

import asyncio
from collections import deque
from collections.abc import Callable
from dataclasses import dataclass, replace

from .. import fast
from ..audio.utterance import is_stop
from ..clock import spoken_now
from ..commands import Command, parse_line, quote
from ..fast.text import stem
from . import broker
from .fast_session import arabic

CAPABILITY = "queue"
# Eight requests in hand at most: the one that runs and seven that wait. The
# ninth is refused, and said so.
MAX_WAITING = 7
# How long a question of ours holds the queue for its answer.
ANSWER_S = 30.0
# A level line beside a job: the client runs it after the command it is on.
BESIDE_TIMEOUT_S = 8.0
# Lines that touch nothing a running job uses (commands.LEVEL_ACTIONS and mute).
BESIDE_ACTIONS = frozenset({"volume", "brightness", "brighter", "dimmer", "mute", "unmute"})
TITLE_CHARS = 80


def log(line: str) -> None:
    from .session import log as session_log  # session imports this module

    session_log(line)


_REST = frozenset(
    fast.key_of(p)
    for p in (
        "امسح الطابور",
        "فضي الطابور",
        "الغي الباقي",
        "الغ الباقي",
        "الغي اللي بعده",
        "انسى الباقي",
        "انس الباقي",
        "خلاص الباقي",
        "لا تسوي الباقي",
        "clear the queue",
        "cancel the rest",
        "forget the rest",
        "skip the rest",
    )
)


def clears_rest(text: str) -> bool:
    """Does `text` ask to drop what waits, and nothing else?"""
    return fast.key_of(text) in _REST


def beside(lines) -> bool:
    """True when every line only sets a level: nothing else may run beside a job."""
    if not lines:
        return False
    for line in lines:
        cmd = parse_line(line)
        if not isinstance(cmd, Command) or cmd.verb != "window" or cmd.args.get("action") not in BESIDE_ACTIONS:
            return False
    return True


_ON_FRONT = frozenset({"minimize", "maximize", "close", "restore", "left", "right"})


def _in_front(line: str, front: str | None) -> str:
    """`window close` (the window in front) with that window named, so the
    line still means it later; unchanged when it names one already."""
    if front is None or not line.startswith("window "):
        return line
    action = line.removeprefix("window ").strip()
    return f"window {action} {quote(front)}" if action in _ON_FRONT else line


@dataclass
class Waiting:
    text: str
    user: bool = False
    context: str = ""
    learn: bool | None = None
    pointer: dict | None = None
    # A command kept for later whose time has come: its lines, ready to run.
    plan: object | None = None
    # Told the task it became (`Session.describe`), or why it never started.
    started: Callable[[dict], None] | None = None
    dropped: Callable[[str], None] | None = None
    request: broker.Request | None = None  # its record at the door
    linked: tuple[str, bool] | None = None  # the fixed command the voice model says it means (`Session.linked`)


# "لا تفتح المفكرة", "الغي طلب المفكرة", "cancel the search": one request is taken back.
_TAKES_BACK = frozenset(
    fast.key_of(w) for w in "الغي الغ كنسل بطلت بلاش انسى انس شيل cancel forget skip drop".split()
) - {""}
_ABOUT = frozenset(stem(w) for w in fast.words("طلب الطلب امر الامر حق عن من في the request one about"))


def takes_back(text: str) -> tuple[str, ...]:
    """The words that name the request `text` takes back; () when it does not."""
    w = fast.words(text)
    if len(w) < 2 or len(w) > 10 or w[0] not in _TAKES_BACK:
        return ()
    return tuple(s for s in map(stem, w[1:]) if s not in _ABOUT)


def shared(text: str, other: str) -> int:
    """How many words two requests have in common."""
    return len({stem(w) for w in fast.words(text)} & {stem(w) for w in fast.words(other)})


class QueueSession:
    """The queue's half of server.session.Session."""

    def _queue_init(self) -> None:
        self._job = None
        self.waiting: deque[Waiting] = deque()
        self._advancing = False
        self._hold_until: float | None = None
        self._hold_timer = None
        self._job_task = None  # the task the newest job belongs to
        self._beside_n = 0
        self._cleared = 0  # counts every emptying: a request being started then is not
        self._later: list = []  # [timer, plan, words]: commands kept for a time
        self.beside_ids: set[str] = set()
        self._beside_tasks: set = set()

    # Every job of the session is set through here, so the queue moves on
    # when any of them ends: a planner task, a fast command, a reply, an
    # insert or an MCP act.
    @property
    def job(self):
        return self._job

    @job.setter
    def job(self, task) -> None:
        self._job = task
        if task is not None:
            self._job_task = key = getattr(self, "current", None)
            task.add_done_callback(lambda done, key=key: self._request_ended(key, done))
            task.add_done_callback(self._turn_freed)

    def queues(self) -> bool:
        return CAPABILITY in self.capabilities

    def _turn_freed(self, task=None) -> None:
        if task is not None and task is not self._job:
            return  # an older job: the newest one decides
        if not self.waiting:
            return
        if self._job_task is not None and self._job_task in self.asked:
            # It asked the user something: the answer comes first.
            self._hold(ANSWER_S)
            return
        self._advance()

    # ------------------------------------------------- the record at the door
    def _command(self, text: str, linked=None) -> tuple[tuple[str, ...], bool]:
        """(the exact command `text` comes down to, is it a direct one).
        Other words `linked` to the same command come down to the same."""
        if not self.fast_windows() or self.fast_choice is not None:
            return (), False
        front = self.state.get("frontmost_app")
        plan, _ = self._fast_plan(text, front if isinstance(front, str) else None, self.fast_phrases())
        if plan is None and linked:
            action, how = self.linked(text, *linked)
            plan = action if how == fast.RUN and not action.scroll else None
        return (broker.fingerprint(plan.lines), True) if plan is not None else ((), False)

    async def _begin(self, r, start):
        """Start a request and tie its record to the task it became."""
        try:
            t = start()
            if asyncio.iscoroutine(t):
                t = await t
        except BaseException as exc:
            self.broker.end(r, broker.FAILED, str(exc))
            raise
        self.broker.run(r, t["task_id"])
        return t

    def _request_ended(self, key, task) -> None:
        """A job is over: its request gets its end from what the code
        recorded, never from what a model said."""
        r = self.broker.of_task(key)
        if r is None:
            return
        job = self.jobs.get(key)
        notes = self.tasks.notes(key)
        note = notes[-1] if notes else ""
        outcome = job.outcome if job is not None else ""
        if task.cancelled():
            state = broker.STOPPED
        elif key in self.asked:
            state = broker.ASKED
        elif key in self.unseen or outcome == "unchecked":
            state = broker.UNCHECKED
        elif key in self.stopped:
            state = broker.FAILED
        elif self.mode != "drive" and outcome != "said":
            state = broker.PREVIEW
        else:
            state = broker.DONE
        self.broker.end(r, state, note, job, says=note if outcome == "said" else "")

    def _hold(self, seconds: float) -> None:
        loop = asyncio.get_running_loop()
        self._unhold()
        self._hold_until = self.clock.now() + seconds
        self._hold_timer = loop.call_later(seconds, self._held_out)

    def _held_out(self) -> None:
        self._hold_until, self._hold_timer = None, None
        self._advance()

    def _unhold(self) -> None:
        if self._hold_timer is not None:
            self._hold_timer.cancel()
        self._hold_until, self._hold_timer = None, None

    def _advance(self) -> None:
        if self._advancing or not self.waiting or self._hold_until is not None or self.turn_busy():
            return
        self._advancing = True
        task = asyncio.get_running_loop().create_task(self._next())
        self._advance_task = task  # kept: a task nobody holds can be collected

    async def _next(self) -> None:
        try:
            while self.waiting and not self.turn_busy() and self._hold_until is None:
                item, cleared = self.waiting.popleft(), self._cleared
                await self._tell_queue()
                if cleared != self._cleared:
                    # "وقف" landed while this one was being taken: it was
                    # waiting when he said it, so it goes with the rest.
                    self._drop(item, "stopped")
                    continue
                if self.guard_tripped():
                    self._drop(item, "the screen guard stopped the session")
                    continue
                self.request_pointer = item.pointer
                try:
                    r = item.request or self.broker.add(item.text, broker.TIMER, known=True)

                    def begin(item=item):
                        if item.plan is not None:
                            return self._run_plan(item.text, item.plan, None, None, False, False)
                        return self.start(
                            item.text, user=item.user, context=item.context, learn=item.learn, linked=item.linked
                        )

                    t = await self._begin(r, begin)
                except Exception as exc:  # noqa: BLE001 - one request that cannot start never blocks the rest
                    log(f"queue: a waiting request did not start ({type(exc).__name__})")
                    self._drop(item, str(exc))
                    await self.emit("error", code="queue", message=self._not_started(item.text, exc))
                    continue
                if item.started is not None:
                    item.started(t)
                return  # its end moves the queue on
        finally:
            self._advancing = False

    @staticmethod
    def _not_started(text: str, exc: Exception) -> str:
        said = " ".join(text.split())[:TITLE_CHARS]
        if arabic(text):
            return f"ما قدرت أبدأ «{said}»، فكمّلت باللي بعده."[:300]
        return f"Could not start “{said}” ({str(exc)[:120]}); went on with the next one."[:300]

    def _drop(self, item: Waiting, why: str) -> None:
        if item.request is not None:
            self.broker.end(item.request, broker.WITHDRAWN, why)
        if item.dropped is not None:
            item.dropped(why)

    async def _tell_queue(self) -> None:
        if not self.queues():
            return
        nxt = " ".join(self.waiting[0].text.split())[:TITLE_CHARS] if self.waiting else ""
        await self.emit("queue.updated", count=len(self.waiting), next=nxt)

    # ------------------------------------------------------------ for later
    def later_add(self, seconds: float, plan, said: str) -> None:
        """Run `plan` when `seconds` have passed ("بعد دقيقتين"): it takes its
        turn like any request, after whatever is running then."""
        loop = asyncio.get_running_loop()
        entry: list = [None, plan, said]
        entry[0] = loop.call_later(seconds, self._later_due, entry)
        self._later.append(entry)
        log(f"later: one command kept for {seconds:.0f} s ({len(self._later)} kept)")

    def _later_due(self, entry) -> None:
        if entry not in self._later:
            return
        self._later.remove(entry)
        if self.guard_tripped() or len(self.waiting) >= MAX_WAITING:
            log("later: a kept command was dropped (no room, or the screen guard)")
            return
        log("later: a kept command is due")
        self.waiting.append(Waiting(entry[2], plan=entry[1]))
        self._advance()

    def later_count(self) -> int:
        return len(self._later)

    def later_clear(self) -> int:
        """Forget every command kept for later. How many there were."""
        kept, self._later = self._later, []
        for entry in kept:
            entry[0].cancel()
        if kept:
            log(f"later: {len(kept)} kept command(s) dropped")
        return len(kept)

    def clear_queue(self, why: str = "stopped") -> int:
        """Drop everything that waits, and everything kept for later. How
        many there were."""
        self._unhold()
        self._cleared += 1
        later = self.later_clear()
        dropped, self.waiting = list(self.waiting), deque()
        if later and not dropped:
            return later
        for item in dropped:
            self._drop(item, why)
        if dropped:
            log(f"queue: {len(dropped)} waiting request(s) dropped ({why})")
        return len(dropped) + later

    def _same(self, text: str, command=()) -> int | None:
        """0 when `text` is the running request, its place when it waits
        already, None when it is new. The same exact command counts, in
        whatever words ("افتح سطح المكتب", "أظهر سطح المكتب"); a step that is
        meant to repeat ("ارفع الصوت") has none (`broker.fingerprint`)."""
        if command:
            now = self.broker.of_task(self.current)
            if now is not None and now.print == command:
                return 0
            for i, item in enumerate(self.waiting, 1):
                if item.request is not None and item.request.print == command:
                    return i
        key = fast.key_of(text)
        if not key:
            return None
        current = self.tasks.get(self.current) if self.current is not None else None
        if current is not None and fast.key_of(current.title) == key:
            return 0
        for i, item in enumerate(self.waiting, 1):
            if fast.key_of(item.text) == key:
                return i
        return None

    def _take_back(self, words) -> Waiting | None:
        """The one waiting request these words name, taken out of the line."""
        fits = [i for i in self.waiting if set(words) <= {stem(w) for w in fast.words(i.text)}]
        if len(fits) != 1:
            return None
        self.waiting.remove(fits[0])
        self._drop(fits[0], "the user took it back")
        return fits[0]

    async def replace_request(self, text: str) -> None:
        """`text` replaces a request made before: the one it has most words in
        common with, the newest among equals. One that waits only leaves the
        line; the running one is stopped."""
        title = self._running_title() if self.current is not None else ""
        best = max(self.waiting, key=lambda i: shared(text, i.text), default=None)
        for item in self.waiting:
            if best is not None and shared(text, item.text) == shared(text, best.text):
                best = item
        if best is not None and shared(text, best.text) >= max(1, shared(text, title)):
            self.waiting.remove(best)
            self._drop(best, "replaced by a changed request")
            await self._tell_queue()
        elif self.current is not None:
            await self.stop(notify=False, why="the voice assistant replaced it with a changed request", keep_queue=True)

    def _source(self, text: str, user: bool) -> str:
        return broker.LESSON if self._names_a_way(text) else broker.TYPED if user else broker.VOICE

    async def _told(self, say: str, **out) -> dict:
        await self.emit("say", text=say)
        return {**out, "say": say}

    async def _at_the_door(self, text: str, command, source: str) -> dict | None:
        """What is settled before anything runs or waits: a "yes" said to a
        question that only a click answers, a command that was done a moment
        ago, and one that failed as often as it may be tried."""
        ar = arabic(text)
        if self.broker.consent is not None and fast.is_yes_or_no(text):
            return await self._told(
                "الموافقة بالزر فقط: اضغط نعم أو لا في النافذة اللي على الشاشة."
                if ar
                else "Only a click counts here: press Yes or No in the window on the screen.",
                consent=True,
            )
        if self.fast_choice is not None or self.open_question is not None:
            return None  # an answer may be any words
        if (r := self.broker.twin(text, command, source)) is not None:
            log(f"request {r.n}: said again right after it was done; not run again")
            return await self._told("تم قبل لحظات." if ar else "That was done a moment ago.", again=True)
        if (r := self.broker.worn_out(text, command)) is not None:
            log(f"request {r.n}: failed {broker.MAX_TRIES} times; not tried again")
            why = r.why.partition(" [")[0]
            return await self._told(
                f"جربته {broker.MAX_TRIES} مرات وما ضبط، فوقفت. السبب: {why}"[:400]
                if ar
                else f"I tried it {broker.MAX_TRIES} times and it did not work, so I stopped. Why: {why}"[:400],
                worn_out=True,
            )
        return None

    def tell_time(self, ar: bool, about: str = "time") -> str:
        """The PC's own time or date, in the code's words."""
        self.broker.gave_time()
        return spoken_now(ar, about)

    def _says_nothing(self, text) -> bool:
        """ "يلا", "طيب" with nothing of ours waiting for a word."""
        waits = (self.fast_choice, self.open_question, self.way_left, self.teach_pending, self.numbered)
        return self.fast_windows() and fast.says_nothing(text) and all(w is None for w in waits)

    async def ask(
        self,
        text,
        *,
        user=False,
        context="",
        learn=None,
        started=None,
        dropped=None,
        wait=True,
        source=None,
        linked=None,
        heard=False,
        **run,
    ) -> dict:
        """Start `text`, or let it wait its turn. The task as `start` gives
        it, or a dict that says what happened instead: `queued` (its place),
        `beside` (a level set at once), `stopped`, `cleared`.

        wait=False is for the connection's own reader: it cannot wait for
        the app's answer to a level set beside the job, because that answer
        arrives through it. The level is then set in the background.

        Every request comes through here, whoever made it (server/broker.py).
        linked: (command id, sure), what the voice model says the words mean.
        heard: the voice model passed on what it heard (`Session.doubt`).
        `run`: what an MCP client names besides the words (mode, models)."""
        if not text.strip():
            raise ValueError("empty task")
        source = source or self._source(text, user)
        command, known = self._command(text, linked)
        words_only = is_stop(text) or clears_rest(text) or fast.undo.bare(text)
        if not words_only and (settled := await self._at_the_door(text, command, source)) is not None:
            return settled
        if source != broker.MCP and self._says_nothing(text):
            log("words that ask for nothing: nothing was started")
            if heard:
                return {"nothing": True}
            return await self._told("وش تبغاني أسوي؟" if arabic(text) else "What shall I do?", nothing=True)

        if source != broker.MCP and (about := fast.own.asks_clock(text)):
            # Read now, and also while a job runs: it touches nothing.
            say = self.tell_time(arabic(text), about)
            return await self._told(say, clock=True)

        def go():
            r = self.broker.add(text, source, command, known)
            return self._begin(
                r, lambda: self.start(text, user=user, context=context, learn=learn, linked=linked, heard=heard, **run)
            )

        if not self.queues() or source == broker.MCP:
            # Another program needs its task at once, so it never waits in the
            # line: while anything of the user's runs or waits it is refused.
            if source == broker.MCP and self.waiting:
                raise ValueError("busy: the user's own requests are waiting")
            return await go()
        busy = self.turn_busy()
        if not busy and (not self.waiting or self._hold_until is not None):
            # The turn is free: nothing waits, or we asked and this is the answer.
            self._unhold()
            return await go()
        ar = arabic(text)
        if is_stop(text):
            # Typed, or passed on by the voice: the stop word beats everything.
            # The job ends, what waits is dropped, the app is told to stop.
            n = await self.stop(why="the user said stop")
            say = (
                ("وقفت." if not n else f"وقفت، وشلت {n} من الانتظار.")
                if ar
                else ("Stopped." if not n else f"Stopped, and dropped {n} waiting.")
            )
            await self.emit("say", text=say)
            return {"stopped": True, "cleared": n, "say": say}
        if clears_rest(text):
            n = self.clear_queue("the user said to forget the rest")
            await self._tell_queue()
            say = (
                ("ما فيه شي ينتظر." if not n else f"شلت {n} من الانتظار، واللي شغال يكمّل.")
                if ar
                else ("Nothing was waiting." if not n else f"Dropped {n} waiting; the running one goes on.")
            )
            await self.emit("say", text=say)
            return {"cleared": n, "say": say}
        if busy and fast.undo.bare(text):
            title = self._running_title()
            await self.stop(why="the user said undo while it ran", keep_queue=True)
            say = (f"وقفت «{title}»." if title else "وقفت.") if ar else (f"Stopped “{title}”." if title else "Stopped.")
            await self.emit("say", text=say)
            return {"stopped": True, "say": say}
        if busy and (plan := self._beside_plan(text)) is not None:
            if wait:
                return await self._beside(plan, ar)
            task = asyncio.get_running_loop().create_task(self._beside(plan, ar))
            self._beside_tasks.add(task)
            task.add_done_callback(self._beside_tasks.discard)
            return {"beside": None}
        if (words := takes_back(text)) and (gone := self._take_back(words)) is not None:
            await self._tell_queue()
            said = " ".join(gone.text.split())[:TITLE_CHARS]
            return await self._told(f"شلت «{said}» من الانتظار." if ar else f"Dropped “{said}”.", cleared=1)
        if (place := self._same(text, command)) is not None:
            return {"queued": place, "count": len(self.waiting), "same": True}
        if len(self.waiting) >= MAX_WAITING:
            raise ValueError(f"busy: {MAX_WAITING} requests are waiting already")
        item = Waiting(text, user, context, learn, self.request_pointer, started, dropped, linked=linked)
        item.plan = self._meant_now(text)
        item.request = self.broker.add(text, source, command, known)
        self.waiting.append(item)
        log(f"queue: a request waits ({len(self.waiting)} waiting)")
        await self._tell_queue()
        if not busy:
            self._advance()
        return {"queued": len(self.waiting), "count": len(self.waiting)}

    def _meant_now(self, text: str):
        """The plan of a request about "it" ("صغّرها", "سكرها"), fixed while
        the window he means is still the one it is about: by the time its
        turn comes another window is in front. None for every request that
        names what it wants, which is read when its turn comes."""
        if self.mode != "drive" or self.local or not self.fast_windows():
            return None
        front = self.state.get("frontmost_app")
        front = front if isinstance(front, str) and front.strip() else None
        last = self.fast_last()

        def plan(about):
            p, _ = fast.plan(text, platform=self.platform, phrases=self.fast_phrases(), front_app=front, last=about)
            return p

        with_it, alone = plan(last), plan(None)
        if with_it is None or with_it.kind in ("learned", "several") or with_it.scroll:
            return None
        if alone is not None and alone.lines == with_it.lines:
            # Named, or about the window in front: name that window now.
            lines = tuple(_in_front(line, front) for line in with_it.lines)
            return None if lines == with_it.lines else replace(with_it, lines=lines)
        return with_it  # about the last thing done: these lines name it

    def _running_title(self) -> str:
        t = self.tasks.get(self.current) if self.current is not None else None
        return " ".join(t.title.split())[:TITLE_CHARS] if t is not None else ""

    # ------------------------------------------------- a level, beside a job
    def _beside_plan(self, text: str):
        """The plan that sets the volume or the brightness now, while a job
        runs. None when `text` is not such a request, or it cannot be done
        safely beside one: then it waits like any other."""
        if self.mode != "drive" or self.local or not self.fast_windows() or self.frames_held is not None:
            return None
        if self.ring.newest() is None:
            return None
        plan, _ = fast.plan(text, platform=self.platform, phrases=self.fast_phrases(), front_app=None, last=None)
        return plan if plan is not None and beside(plan.lines) else None

    async def _beside(self, plan, ar: bool) -> dict:
        frame = self.ring.newest()
        for line in plan.lines:
            self._beside_n += 1
            cmd_id = f"q_{self._beside_n:012d}"
            self.beside_ids.add(cmd_id)
            try:
                item = dict(cmd_id=cmd_id, line=line, seq=frame.seq, frame_seq=frame.seq, mode=self.mode)
                reply = await self.request(cmd_id, "computer.commands", BESIDE_TIMEOUT_S, cmds=[item])
            finally:
                self.beside_ids.discard(cmd_id)
            if not reply or reply.get("ok") is not True:
                error = str((reply or {}).get("error") or "no acknowledgement")
                log(f"queue: beside the job, not done: {line.split()[1]} ({error.split(':')[0]})")
                say = fast.speak.failed(line, error, "", ar)
                await self.emit("error", code="instant", message=say[:300])
                return {"beside": False, "say": say}
        log(f"queue: beside the job: {plan.label}")
        say = f"تم: {plan.label}." if ar else f"Done: {plan.label}."
        await self.emit("say", text=say)
        return {"beside": True, "say": say}
