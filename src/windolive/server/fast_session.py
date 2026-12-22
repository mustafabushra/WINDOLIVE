"""The session's side of fast commands (src/windolive/fast): what a request
means before any model is asked, and what happens when a line of it could
not run.

    taught phrase -> its meaning -> teaching / an answer to our question
    -> fast plan -> instant command -> a name to try -> the planner

A name the client does not find, or a window that is not open, is not the
end: the planner takes the same task over and is told what already ran. A
name that fits several things is asked about, once, with the real choices.
"""

from __future__ import annotations

import asyncio
from dataclasses import dataclass, replace

from .. import fast, instant
from ..commands import element_name, parse_line, quote
from ..elements import ElementStore, parse_table
from ..fast.text import is_arabic
from ..platforms import resolve_platform

TARGET_S = 180.0  # "صغرها" is about the last command's window for this long
QUESTION_S = 180.0  # a new request may answer the planner's question for this long
NOT_THERE = ("open_not_found", "window_not_found")


@dataclass(frozen=True)
class FastRun:
    """A fast task under way: its plan, and the request as the user said it."""

    plan: fast.Plan
    text: str
    learn: bool = False  # the planner's way may be learned if it takes over


def log(line: str) -> None:
    from .session import log as session_log

    session_log(line)


def arabic(text: str) -> bool:
    return any(is_arabic(w) for w in str(text).split())


def same_element(old: dict, table) -> int | None:
    """The number `old` has in `table`: the same kind and name in the same
    place, or the only one of that kind and name when it moved."""

    def is_it(el):
        return el["role"] == old["role"] and element_name(el) == element_name(old) and el.get("enabled") is not False

    like = [(n, el) for n, el in table.elements.items() if is_it(el)]
    for n, el in like:
        if all(abs(el[k] - old[k]) <= 3 for k in ("x", "y", "w", "h")):
            return n
    return like[0][0] if len(like) == 1 and element_name(old) else None


class FastSession:
    """Mixed into Session. State: `_fast_phrases`, `last_fast`,
    `fast_runs`, `fast_choice`, `fast_target`, `fast_done`,
    `open_question`, `numbered`."""

    def fast_windows(self) -> bool:
        """Fast commands here: the user's PC runs Windows, and the session is
        not bound to one app (its words are about that app, and a fast
        command would act outside it)."""
        try:
            return resolve_platform(self.platform) == "windows" and not self.target_app
        except ValueError:
            return False

    # ------------------------------------------------- from request to request
    def hand_over(self) -> dict | None:
        """The short memory the app's next session starts with: in memory
        only, and only while it is still about the last request."""
        if not self.fast_windows():
            return None
        marks = {
            k: getattr(self, k)
            for k in ("last_fast", "fast_done", "fast_target", "open_question", "switch_told", "numbered")
        }
        phrases = self._fast_phrases
        return {
            "t0": self.clock.t0_mono,
            "mode": self.mode,
            "marks": {k: v for k, v in marks.items() if v is not None},
            "choice": self.fast_choice,
            # A model that is over its limit is not asked again by each new
            # request: the one that took over goes on (providers/fallback.py).
            "planners": dict(self._planners),
            # Memory is off: what was taught lives as long as the app runs.
            "phrases": phrases if phrases is not None and phrases.path is None else None,
        }

    def take_over(self, short: dict | None) -> None:
        """`short`: hand_over() of the app's last session."""
        if not short or not self.fast_windows():
            return
        self._planners.update(short["planners"])
        if short["phrases"] is not None and self.fast_phrases().path is None:
            self._fast_phrases = short["phrases"]
        if short["mode"] != self.mode or self.clock.now() + self.clock.t0_mono < short["t0"]:
            return
        shift = short["t0"] - self.clock.t0_mono  # that session's clock -> this one's
        for name, (t, *rest) in short["marks"].items():
            setattr(self, name, (t + shift, *rest))
        if (c := short["choice"]) is not None:
            self.fast_choice = replace(c, t=c.t + shift)

    def note_question(self, request: str, question: str) -> None:
        self.open_question = (self.clock.now(), str(request)[:300], str(question)[:400])

    def question_hint(self) -> str | None:
        """For the planner: the question the user may be answering now. Told
        once."""
        q, self.open_question = self.open_question, None
        if q is None or not 0 <= self.clock.now() - q[0] <= QUESTION_S:
            return None
        return (
            f"Just before this, the user asked: {q[1]!r}, and Windolive asked back: {q[2]!r}. "
            "This request may be the answer: then do the earlier request with it. If it is a new request, "
            "forget the earlier one."
        )

    def fast_last(self) -> fast.Target | None:
        """What "it" is: the last command's window, while that is recent."""
        if self.fast_target is None or not 0 <= self.clock.now() - self.fast_target[0] <= TARGET_S:
            return None
        return self.fast_target[1]

    def note_target(self, target: fast.Target | None) -> None:
        self.fast_target = (self.clock.now(), target) if target is not None else None

    def note_target_lines(self, confirmed) -> None:
        """After a planner task: "it" is what its last open or window line
        was about, else unknown."""
        target = None
        for entry in confirmed:
            line, _, status = entry.rpartition(" (")
            if status != "ok)":
                continue
            p = parse_line(line)
            verb = getattr(p, "verb", "")
            if verb == "open":
                text = str(p.args["text"])
                name = text.partition(" profile ")[0]
                target = None if "://" in text else fast.Target(name, line)
            elif verb == "window":
                name = str(p.args["text"])
                target = fast.Target(name) if name and p.args["action"] != "close" else None
        self.note_target(target)

    def fast_start(self, text, app, mode, decider, user, learn):
        """The task that does `text` without a model, or None."""
        if not self.fast_windows():
            return None
        phrases = self.fast_phrases()
        said = text
        if self.fast_correction(text) is not None:
            self.fast_choice = None
            return None
        if (reply := self._fast_answer(text, app)) is not None:
            if isinstance(reply, str):
                return self.start_reply(text, reply, user=user)
            return self._run_plan(said, reply, mode, decider, user, learn)
        if (pick := self._numbers_start(text)) is not None:
            if isinstance(pick, fast.Plan):
                return self._run_plan(said, pick, mode, decider, user, False)
            return self.start_reply(text, pick, user=user)
        if (back := self._fast_undo(text)) is not None:
            if isinstance(back, str):
                return self.start_reply(text, back, user=user)
            return self._run_plan(said, back, mode, decider, user, False)
        if taught := fast.teach.parse(text):
            return self._teach(text, *taught, user=user)
        if fast.choices.is_ask_again(text):
            self._fast_write(phrases.ask_profiles)
            return self.start_reply(
                text,
                "تمام، بسألك عن البروفايل كل مرة." if arabic(text) else "OK, I will ask which profile every time.",
                user=user,
            )
        plan, why = fast.plan(text, platform=self.platform, phrases=phrases, front_app=app, last=self.fast_last())
        if plan is None:
            intent = instant.match(
                text, last_scroll=self.last_scroll, now=self.clock.now(), platform=self.platform, app=app
            )
            if intent is not None and (
                intent.kind != "open" or "://" in intent.text or intent.text.startswith("mailto:")
            ):
                return None  # start() runs it
            plan = fast.attempt(text, platform=self.platform, phrases=phrases)
            if plan is None and intent is not None and not phrases.blocked(fast.key_of(text)):
                line = f"open {quote(intent.text)}"
                plan = fast.Plan(
                    (line,),
                    f"open {intent.text}",
                    kind="open",
                    id=intent.text,
                    key=fast.key_of(text),
                    target=fast.Target(intent.text, line),
                    tries=True,
                )
        if plan is None:
            log(f"fast command: none ({why})")
            return None
        if any(line.startswith("numbers ") for line in plan.lines) and not self.can_number():
            return None
        return self._run_plan(said, plan, mode, decider, user, learn)

    def _run_plan(self, text, plan, mode, decider, user, learn):
        lines = fast.choices.with_saved(plan.lines, self.fast_phrases().profiles())
        plan = replace(plan, lines=lines)
        return self.start_fast(text, plan, mode, decider, user=user, learn=learn)

    def _fast_undo(self, text):
        """The plan that takes the last fast command back, when asked to: or
        what to say when taking it back would delete something."""
        if self.fast_done is None:
            return None
        t, lines = self.fast_done
        if (name := fast.undo.new_folder(lines)) and fast.undo.asked(text, self.clock.now() - t):
            return (
                f"آخر شي سويته هو مجلد «{name}». التراجع عنه يعني أحذفه، فاحذفه أنت لو ما تبيه."
                if arabic(text)
                else f"The last thing I did was make the folder “{name}”. Taking that back means deleting it, "
                "so delete it yourself if you do not want it."
            )
        if not fast.undo.asked(text, self.clock.now() - t) or (back := fast.undo.reverse(lines)) is None:
            return None
        return fast.Plan(
            back,
            "تراجع" if arabic(text) else "undo",
            kind="undo",
            id="undo",
            key=fast.key_of(text),
            clears_target=False,
        )

    # ----------------------------------------------------------- the choice
    def _fast_answer(self, text, app):
        """What an answer to our question does: a Plan to run, a reply to
        say, or None when `text` is a new request."""
        c = self.fast_choice
        if c is None:
            return None
        self.fast_choice = None  # asked once: anything else is a new request
        if not 0 <= self.clock.now() - c.t <= fast.choices.ANSWER_S:
            return None
        if fast.choices.is_cancel(text):
            return "تمام، ما سويت شي." if arabic(c.text) or arabic(text) else "OK, nothing was opened."
        option = fast.choices.answer(c, text)
        if option is None:
            return None
        if option not in c.options:
            # A name in other letters, or a new request that looks like one.
            hit, _ = fast.plan(text, platform=self.platform, front_app=app, last=self.fast_last())
            if hit is not None:
                return None
        line = fast.choices.line_for(c, option)
        if c.kind == "profile" and fast.choices.wants_always(text):
            key = fast.choices.browser_key(c.line)
            named = fast.choices.browser_key(f'open "{c.browser} profile ?"') if c.browser else None
            for k in {key, named} - {None}:
                self._fast_write(self.fast_phrases().prefer, k, option)
        p = parse_line(line)
        name = str(p.args["text"]).partition(" profile ")[0]
        action = p.args.get("action")
        return fast.Plan(
            (line, *c.rest),
            f"{c.browser} {option}".strip() if c.kind == "profile" else option,
            kind="answer",
            id=option,
            target=fast.Target(name, line if p.verb == "open" else "") if action != "close" else None,
            clears_target=action == "close",
            tries=True,
        )

    def ask_choice(self, t, choice):
        """Put the question to the user; the next request may answer it."""
        self.fast_choice = choice
        self.last_fast = None  # "لا" now answers the question; it corrects nothing
        self.asked.add(t.id)
        q = fast.choices.question(choice)
        self.note_question(choice.text or t.title, q)
        self.tasks.note(q, t.id)
        return q

    # --------------------------------------------------- what was not done
    def note_not_done(self, t, b) -> None:
        """The steps of this job that were refused and never worked later:
        the voice model is told, so it does not say they were done."""
        worked = {e.removesuffix(" (ok)") for e in b.confirmed if e.endswith(" (ok)")}
        ar = arabic(t.title)
        left = [fast.speak.step(c, ar) for c in b.refusals if c.raw not in worked]
        self.not_done[t.id] = list(dict.fromkeys(left))[:4]
        while len(self.not_done) > 32:
            self.not_done.pop(next(iter(self.not_done)))

    # ------------------------------------------------------ running the lines
    def can_number(self) -> bool:
        return "ax.query" in self.capabilities and not self.local

    async def run_lines(self, b, lines, ar) -> int:
        """Run a command's lines in order, up to the first that does not
        work. `numbers show` and `numbers hide` are done here, the others by
        the client. How many worked."""
        done = 0
        while done < len(lines):
            line = lines[done]
            if line in (fast.NUMBERS, fast.NO_NUMBERS):
                show = line == fast.NUMBERS
                await self.emit("say", text=await (self._show_numbers(ar) if show else self._hide_numbers(ar)))
                done += 1
                continue
            batch = []
            for line in lines[done:]:
                if line in (fast.NUMBERS, fast.NO_NUMBERS):
                    break
                batch.append(line)
            before = len(b.timings)
            await b.raw(batch)
            for m in b.timings[before:]:
                if m.extra.get("error") or m.extra.get("verdict") == "deny":
                    return done
                done += 1
            if len(b.timings) - before < len(batch):
                return done  # stopped on the way
        return done

    # -------------------------------------------- numbers on the buttons
    def _numbers_start(self, text):
        """A reply to give (words, or a job that finds them), a Plan that
        presses the number said, or None when `text` is about neither."""
        if not self.can_number():
            return None
        ar = arabic(text)
        if fast.numbers.asked(text):
            return self._show_numbers(ar)
        if fast.numbers.hide(text):
            self.numbered = None
            return self._hide_numbers(ar)
        up, now = self.numbered, self.clock.now()
        if up is None or not 0 <= now - up[0] <= fast.numbers.SHOWN_S:
            return None
        n = fast.numbers.chosen(text)
        if n is None:
            return None
        if up[1].get(n) is None:
            return f"ما فيه رقم {n} على الشاشة." if ar or up[2] else f"There is no number {n} on the screen."
        return fast.Plan((f"press #{n}",), f"رقم {n}" if ar else f"number {n}", kind="pick", id="number")

    async def _show_numbers(self, ar):
        self.numbered = None
        reply = await self.ax_reply(3.0, show=True)
        table = None
        if reply and reply.get("table"):
            data = {k: reply.get(k) for k in ("table", "frame", "elements")}
            try:
                table = parse_table(data | {"frame_seq": 0})
            except ValueError as exc:
                log(f"numbers: {exc}")
        if table is None or not len(table):
            return (
                "ما لقيت أزرار أقدر أرقمها في النافذة اللي قدامك."
                if ar
                else "I found no buttons to number in the window in front."
            )
        self.numbered = (self.clock.now(), table, ar)
        return "قل رقم الزر اللي تبيه." if ar else "Say the number of the button you want."

    async def _hide_numbers(self, ar):
        await self.ax_reply(3.0, show=False)
        return "تمام." if ar else "OK."

    async def numbered_lines(self, b, run, frame):
        """`press #N` for the control that had this number, as it is now: the
        app is read again, and the control must still be there. Its table is
        given to `b`, so the gate knows what is pressed (Send still asks)."""
        n = int(run.plan.lines[0].partition("#")[2])
        up, self.numbered = self.numbered, None
        gone = instant.InstantError(
            "الشاشة تغيّرت بعد الأرقام. قل: ورني الأرقام، واختر من جديد."
            if arabic(run.text) or (up and up[2])
            else "The screen changed since the numbers were shown. Say “show numbers” and pick again."
        )
        reply = await self.ax_reply(3.0)
        old = up[1].get(n) if up else None
        if old is None or not reply or not reply.get("table"):
            raise gone
        data = {k: reply.get(k) for k in ("table", "frame", "elements")}
        try:
            table = parse_table(data | {"frame_seq": 2**31 - 1})  # as new as any frame this line runs on
        except ValueError:
            raise gone from None
        now = same_element(old, table)
        if now is None or not table.fits(frame.width, frame.height):
            raise gone
        b.elements = ElementStore()
        b.elements.put(table)
        return [f"press #{now}"]

    # ------------------------------------------------------------- teaching
    def _teach(self, text, phrase, meaning, user):
        phrases = self.fast_phrases()
        key = fast.key_of(phrase)
        ar = arabic(text)
        if not key or key == fast.key_of(meaning):
            return None
        self._fast_write(phrases.teach, key, phrase, meaning)
        log("fast command: a phrase was taught")
        if phrases.path is None:
            tail = (
                " (لهالجلسة فقط: شغّل الذاكرة من الإعدادات عشان أحفظها.)"
                if ar
                else " (For this session only: turn Memory on in Settings to keep it.)"
            )
        else:
            tail = ""
        reply = f"فهمت. لما تقول «{phrase}» بسوي: {meaning}." if ar else f"Got it. “{phrase}” now means: {meaning}."
        return self.start_reply(text, reply + tail, user=user)

    def start_reply(self, text, reply, user=False):
        """A task that only answers: no line, no model."""
        t = self.tasks.add(text, activate=True)
        if user:
            self.user_tasks.add(t.id)
        self.stopped.discard(t.id)
        self.asked.discard(t.id)
        self.current = t.id
        self.quick_task = t.id
        self.job = asyncio.create_task(self._reply(t, reply))
        return self.describe(t)

    async def _reply(self, t, reply):
        await self.publish_tasks()
        if asyncio.iscoroutine(reply):
            reply = await reply
        await self.emit("say", text=reply)
        self.tasks.note(reply, t.id)
        self.tasks.done(t.id)
        self.current = None
        await self.publish_tasks()
        await self.label("Listening")

    # ---------------------------------------------------- when a line failed
    async def fast_failed(self, t, b, run, lines, at, error):
        """Line `at` of a fast task was refused with `error`: "asked" after a
        question, "ran" when another way worked, "planner" when the planner
        should take the task, or None (tell the user)."""
        code = str(error).split(":")[0].strip()
        failed, rest = lines[at], lines[at + 1 :]
        choice = fast.choices.parse(error, failed, rest, text=run.text, t=self.clock.now())
        if choice is not None:
            await self.emit("say", text=self.ask_choice(t, choice))
            return "asked"
        if code == "window_not_found" and run.plan.fallback and failed in run.plan.lines:
            fallback = fast.choices.with_saved(run.plan.fallback, self.fast_phrases().profiles())
            from .session import NoModel

            again = self.brain(model=NoModel())  # the refusal ended this one's turn
            await again.raw(list(fallback))
            b.confirmed[:] = again.confirmed
            b.refused = again.refused
            if any(m.extra.get("verdict") == "deny" for m in again.timings):
                return None
            bad = next((m.extra["error"] for m in again.timings if m.extra.get("error")), None)
            if bad is None:
                return "ran"
            choice = fast.choices.parse(bad, fallback[-1], (), text=run.text, t=self.clock.now())
            if choice is not None:
                await self.emit("say", text=self.ask_choice(t, choice))
                return "asked"
            code = str(bad).split(":")[0].strip()
        if code == "files_undo" and run.plan.id == "undo":
            # Asked for in words, over the user's files: the gate asks first,
            # with what it may take back (safety/plain.py).
            from .session import NoModel

            again = self.brain(model=NoModel())
            await again.raw(["window undo_files"])
            b.confirmed[:] = again.confirmed
            b.refused = again.refused
            return "ran" if again.refused is None else None
        return "planner" if code in NOT_THERE and self.planner_ready() else None

    def planner_ready(self) -> bool:
        from .dispatch import scripted

        spec = self.cfg.provider
        if scripted(spec) and not self.scripted_ok(self.mode):
            return False
        try:
            self.require_key(spec)
        except ValueError:
            return False
        return True

    async def fast_takeover(self, t, b, run, error):
        """The planner does the task a fast command could not, told what ran."""
        ran = [e for e in b.confirmed if e.endswith(" (ok)")]
        hint = (
            f"A quick try at this task stopped: the PC answered {str(error)[:300]!r}. "
            + (f"Already done, do not repeat: {'; '.join(ran)[:400]}. " if ran else "")
            + "Look at the screenshot and do what the user asked, by the exact names you can see. "
            "If there is no such thing on this PC, say so."
        )
        log(f"fast command: handed to the planner ({str(error).split(':')[0]})")
        self.last_fast = None
        if run.learn:
            self.fast_learn[t.id] = run.text
        self.task_context[t.id] = "\n".join(x for x in (self.task_context.get(t.id, ""), hint) if x)
        try:
            planner = self.brain(planning=True)
        except Exception as exc:  # noqa: BLE001 - told to the user like any crash
            await self.task_crashed(t, exc)
            self.tasks.done(t.id)
            self.current = None
            await self.publish_tasks()
            await self.label("Listening")
            return
        await self.plan(planner, t)
