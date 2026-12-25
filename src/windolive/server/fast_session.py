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
from typing import NamedTuple

from .. import fast, instant, writing
from ..audio.utterance import is_stop
from ..commands import element_name, parse_line, quote
from ..elements import ElementStore, parse_table
from ..fast.text import is_arabic
from ..platforms import resolve_platform

PICTURE_S = 900.0  # "أرسل التصوير" is about the last screenshot for this long
TARGET_S = 180.0  # "صغرها" is about the last command's window for this long
MAX_REQUEST = 2000  # characters of a request that a question is about
ANSWER_S = 30.0  # the next words are the text to write for this long after the question
QUESTION_S = 180.0  # a new request may answer the planner's question for this long
DRAFT_S = 600.0  # "send it to Sami" is about the message opened without a receiver for this long
UNDO_DEEP = 20  # how many direct commands are kept for "تراجع", newest last
# `fast_takeover`: nothing failed. An answer ran in the middle of a job.
RESUMES = "answered: the job goes on"
RESUME_HINT = (
    "The user's request is {request!r}. One step of it fitted several things, Windolive asked which one, and "
    "{how}: {answer!r}. Already done and checked by the PC, never repeat it: {ran}. Do only what is left of the "
    "request, by the exact names you can see. If nothing is left, write done and nothing else."
)
NOT_THERE = ("open_not_found", "window_not_found", "files_missing", "files_folder")
FIND_S = 6.0  # a control of a shown job may take this long to appear (its window opens first)
WAY_WAITS_S = 600.0  # a shown job waits this long for the user to type a password
_SAVE_IT = frozenset({"احفظها", "احفظه", "احفظ", "احفظي", "احفظيها", "save"})


@dataclass(frozen=True)
class FastRun:
    """A fast task under way: its plan, and the request as the user said it."""

    plan: fast.Plan
    text: str
    learn: bool = False  # the planner's way may be learned if it takes over


class _People:
    """fast.mail.People over «ذاكرتي» and what was typed in this session."""

    def __init__(self, mine, typed):
        self.mine, self.typed = mine, typed

    def address_of(self, name):
        return self.mine.address_of(name)

    def last_to(self):
        return self.mine.last_to()

    def trusts(self, address):
        return address.lower() in self.typed or self.mine.knows(address)


def log(line: str) -> None:
    from .session import log as session_log

    session_log(line)


def arabic(text: str) -> bool:
    return any(is_arabic(w) for w in str(text).split())


def _slow_window(ar: bool) -> str:
    if ar:
        return "البرنامج اللي قدامك بطيء وما رد، فما قدرت أقرأ أزراره. جرّب بعد شوي."
    return "The program in front is slow and did not answer, so I could not read its buttons. Try again in a moment."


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


# Drawing or handwriting with the mouse (0.9.10: the weak model pressed the
# pencil button again and again, then asked the person to write it himself).
_FREEHAND = {"ارسم", "ارسمي", "ارسملي", "بالقلم", "بالفرشاه", "بالريشه", "draw", "sketch", "handwrite", "pencil"}
FREEHAND_HINT = (
    "This asks for drawing or handwriting with the mouse. Choose the tool once, then draw with `drag` "
    "strokes on the canvas: several short drags make a shape or a letter. Never press the same tool again "
    "when nothing changed, and never ask the user to do the drawing themselves. If you cannot do it, say "
    "so plainly in one sentence and end."
)


def freehand_hint(text):
    """For the planner, when the request is to draw or write by hand."""
    return FREEHAND_HINT if _FREEHAND & set(fast.words(text)) else None


NOT_IT, TEXT, MEANT, CHANNEL = "not it", "text", "meant", "channel"


class OpenQuestion(NamedTuple):
    """The one question of ours that waits for an answer."""

    t: float  # brain clock
    request: str  # what it is about
    question: str
    # What answers it: "yes" (do you mean `about`?), "name" (what to open or
    # write), "" (any words: the planner is told of the question), NOT_IT (the
    # words after it were another request: only that one's planner is told),
    # TEXT (what to write: the next words are it), MEANT (were these words
    # meant for the app at all?), CHANNEL (WhatsApp or email, for a message).
    waits: str = ""
    about: str = ""  # "yes": the fixed command's id
    step: int = 0  # TEXT, MEANT: 1 the voice has asked it, 2 the user began to answer

    @property
    def lasts(self) -> float:
        return ANSWER_S if self.waits in (TEXT, MEANT) else QUESTION_S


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
            for k in (
                "last_fast",
                "fast_target",
                "open_question",
                "switch_told",
                "numbered",
                "last_picture",
                "teach_pending",
                "way_left",
                "paused_job",
            )
        }
        phrases = self._fast_phrases
        return {
            "t0": self.clock.t0_mono,
            "mode": self.mode,
            "marks": {k: v for k, v in marks.items() if v is not None},
            "choice": self.fast_choice,
            "ops": list(self.fast_ops),
            "undo_t": self._undo_t,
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
            made = OpenQuestion._make if name == "open_question" else tuple
            setattr(self, name, made((t + shift, *rest)))
        if (c := short["choice"]) is not None:
            self.fast_choice = replace(c, t=c.t + shift)
        self.fast_ops = [replace(o, t=o.t + shift) for o in short.get("ops", [])]
        self._undo_t = None if short.get("undo_t") is None else short["undo_t"] + shift

    # ------------------------------------------ what was done, for "تراجع"
    @property
    def fast_done(self):
        """(brain clock, lines) of the last direct command that has not been
        taken back; None when there is none."""
        return (self.fast_ops[-1].t, self.fast_ops[-1].lines) if self.fast_ops else None

    @fast_done.setter
    def fast_done(self, value):
        if value is None:
            self.fast_ops.clear()  # a planner job, or a new start: nothing of ours is on top any more
            self._undo_t = None
        elif self.fast_ops and tuple(value[1]) == self.fast_ops[-1].lines:
            self.fast_ops[-1] = replace(self.fast_ops[-1], t=value[0])
        else:
            self.undo_push("", value[1], t=value[0])

    def undo_push(self, words, lines, t=None):
        """Record a direct command that ran, with whether it can be taken
        back and how (fast/undo.py `Op`): decided now, not when asked."""
        self.fast_ops.append(fast.undo.op(self.clock.now() if t is None else t, words, lines))
        del self.fast_ops[:-UNDO_DEEP]
        self._undo_t = None

    def undo_took(self):
        """Our undo ran: that operation is off the record, and a "تراجع"
        said right after means the one before it."""
        if self.fast_ops:
            self.fast_ops.pop()
        self._undo_t = self.clock.now()

    def note_question(self, request: str, question: str, waits: str = "", about: str = "") -> None:
        # A request may hold a whole message, and its last words count.
        self.open_question = OpenQuestion(
            self.clock.now(), str(request)[:MAX_REQUEST], str(question)[:400], waits, about
        )

    def question_moves(self, step: int) -> None:
        """The time to answer counts from the end of the spoken question
        (step 1), and an answer that began in time is in time (step 2)."""
        up = self.open_question
        if up is None or up.waits not in (TEXT, MEANT) or step <= up.step:
            return
        if 0 <= self.clock.now() - up.t <= up.lasts:
            self.open_question = up._replace(t=self.clock.now(), step=step)

    def drop_question(self) -> None:
        """The user said stop: no words are an answer any more."""
        if self.open_question is not None and self.open_question.waits:
            self.open_question = None
        if self.paused_job is not None and self.paused_job[2].paused == "long":
            self.paused_job = self.open_question = None  # stop, to «أكمل؟», is a no

    def answered_in_words(self, text) -> tuple[str, str, bool] | None:
        """`text` after a question whose answer is not a direct command:
        (the whole request it makes, what to say instead of running it, does
        the question stay open). None: a request of its own."""
        up = self.open_question
        if up is not None and up.waits == CHANNEL:
            return self._channel_answered(up, text)
        if up is None or up.waits not in (TEXT, MEANT):
            return None
        self.open_question = None
        if not 0 <= self.clock.now() - up.t <= up.lasts:
            return None  # too late: nothing is written, and these words are new
        ar = arabic(up.request) or arabic(text)
        if up.waits == MEANT:
            if fast.is_yes(text):
                return up.request, "", False
            if is_stop(text) or fast.is_yes_or_no(text) or fast.choices.is_cancel(text):
                return text, "تمام." if ar else "OK.", False
            rest = fast.after_yes(text)
            asked = {fast.key_of(up.request), fast.key_of(fast.after_yes(up.request) or "")} - {""}
            if fast.key_of(rest or text) in asked:
                # The voice model often answers our question by sending the
                # request again, whole, and not the person's "نعم" (0.9.19 on
                # the owner's laptop: the same question came back without end).
                # Once the question was spoken, a model speaks or sends only
                # after the person did, so the request again is the yes. Before
                # that (step 0) it is a copy, and the question stays open.
                if up.step:
                    return up.request, "", False
                self.open_question = up
                return text, up.question, True
            if rest:
                return rest, "", False  # "ايوه، اضغط F": a yes, and the request in their own words
            return None
        front = self.state.get("frontmost_app")
        app = self.target_app or (front if isinstance(front, str) else None)
        plan, _ = self._fast_plan(text, app, self.fast_phrases())
        what, words = fast.told_to_write(text)
        if what == "text" and words == text.strip() and plan is not None and plan.score >= 1.0:
            return None  # a command the code knows, word for word
        if what == "text":
            if not any(q in words for q in '"“”«»'):
                words = f"«{words}»"  # words to write, whatever they say: never read as commands
            return f"{up.request.rstrip(' :،,.')}: {words}", "", False
        if what == "nothing":
            return text, "تمام، ما كتبت شي." if ar else "OK, nothing was written.", False
        if what == "new":
            return None
        self.note_question(up.request, up.question, TEXT)
        return text, up.question if what == "again" else "خذ وقتك." if ar else "Take your time.", True

    def doubt(self, text, linked=None) -> str | None:
        """One question for words the voice passed on as a request, when the
        code sees no sign of a request in them: they may have been said to
        somebody else. Noted as the open question."""
        up = self.open_question
        if up is not None and not (up.waits == NOT_IT and up.about):
            return None  # these words may answer that question
        if up is not None and fast.after_yes(text) is not None:
            return None  # "تقصد «نافذة جديدة»؟" "ايوه، نافذة مفكرة جديدة": an answer, so meant for the app
        if self.mine_hint or fast.asks_for_something(text):
            return None
        if linked and self.linked(text, *linked)[0] is not None:
            return None
        ar = arabic(text)
        said = " ".join(text.split()).strip(" .،؟?!")
        if len(fast.words(text)) == 1:
            q = f"سمعت: «{said}». وش تبغى فيه؟" if ar else f"I heard “{said}”. What shall I do with it?"
            self.note_question(text, q)
        else:
            q = f"تقصدني؟ أسوي: «{said[:200]}»؟" if ar else f"Talking to me? Shall I do: “{said[:200]}”?"
            self.note_question(text, q, MEANT)
        log("no sign of a request in the words; the user is asked")
        return q

    def question_left(self) -> None:
        """A direct command ran instead of an answer: the question is over."""
        if self.open_question is not None and self.open_question.waits == NOT_IT:
            self.open_question = None

    def question_hint(self) -> str | None:
        """For the planner: the question the user may be answering now. Told
        once."""
        q, self.open_question = self.open_question, None
        self.answered = ("", "")
        if q is None or not 0 <= self.clock.now() - q[0] <= QUESTION_S:
            return None
        self.answered = (q[1], q[2])  # for the brain that gets the hint (SessionBrain.answers)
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

    def has_picture(self) -> bool:
        """Is the last screenshot recent enough to be "the picture"?"""
        up = self.last_picture
        return up is not None and 0 <= self.clock.now() - up[0] <= PICTURE_S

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

    def fast_start(self, text, app, mode, decider, user, learn, linked=None):
        """The task that does `text` without a model, or None. `linked`:
        (command id, sure), what the voice model says the words mean."""
        if not self.fast_windows():
            return None
        phrases = self.fast_phrases()
        said = text
        was = self.last_fast_said
        if self.fast_correction(text) is not None:
            self.fast_choice = None
            # "لا، قصدي ...": what they meant runs at once when it is a direct
            # command, and is kept as the meaning of the first words only
            # when they then say to keep it. Nothing is learned from a "no".
            if (rest := fast.meant(text)) and was and fast.key_of(was) != fast.key_of(rest):
                ar = arabic(text)
                self.fast_offer = (
                    f"تبغاني أحفظ إن «{was}» يعني «{rest}»؟ قل: احفظها."
                    if ar
                    else f"Shall I keep that “{was}” means “{rest}”? Say: save."
                )
                started = self._fast_rest(rest, said, app, mode, decider, user, False, phrases)
                self.fast_offer = ""
                if started is not None:
                    self.teach_pending = (self.clock.now(), was, rest)
                return started
            return None
        if (reply := self._near_answer(text)) is not None:
            if isinstance(reply, str):
                return self.start_reply(text, reply, user=user)
            return self._run_plan(said, reply, mode, decider, user, False)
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
        if (kept := self._fast_keep(text)) is not None:
            return self.start_reply(text, kept, user=user)
        if (told := self._fast_learned(text)) is not None:
            return self.start_reply(text, told, user=user)
        if (mine := fast.mine.told(text)) is not None:
            return self.start_reply(text, self._mine_keep(text, mine), user=user)
        if taught := fast.teach.parse(text):
            return self._teach(text, *taught, user=user)
        if fast.teach.looks(text) and not any(c in text for c in "?؟"):
            # A lesson nobody could read: never handed to a model, which can
            # only say it learned it (0.9.9 live test).
            return self.start_reply(
                text,
                "ما حفظت شي، ما فهمت الدرس. قلها كذا: إذا قلت الشغل، افتح التنزيلات. "
                "أو قل: وضع التعليم، وسوّها قدامي مرة."
                if arabic(text)
                else "Nothing was saved: I did not understand the lesson. Say it like: when I say work, open Downloads. "
                "Or say: teach mode, and do it once in front of me.",
                user=user,
            )
        # «ذاكرتي»: the person's own words are read as what they said they
        # mean, before the built-in catalogue is asked (fast/mine.py). A
        # lesson with exactly these words is theirs too, and more exact.
        mine = self.fast_mine()
        meant, used = mine.apply(text)
        if used and phrases.meaning(fast.key_of(text)) is None and not self._names_a_way(text):
            started = self._fast_rest(meant, said, app, mode, decider, user, False, phrases)
            if started is None:
                # Not one direct command with their meaning either: the model
                # plans it as it was said, and is told what they mean.
                self.mine_hint = mine.hint(text)
                log("fast command: none (the user's own word; the planner is told its meaning)")
            else:
                self._fast_write(mine.used, used)
            return started
        return self._fast_rest(text, said, app, mode, decider, user, learn, phrases, linked)

    def fast_mine(self):
        """«ذاكرتي» of this user: on disk only while Memory is on."""
        on = bool(getattr(self.cfg, "memory", False) and getattr(self.cfg, "data_dir", ""))
        if self._fast_mine is None or (self._fast_mine.path is not None) != on:
            self._fast_mine = fast.mine.Mine.in_data_dir(self.cfg.data_dir if on else None)
        return self._fast_mine

    # ------------------------------------------------- whom a message is for
    def wrote(self, text):
        """`text` was typed by the person: an address in it is theirs."""
        self.typed_addresses.update(a.lower() for a in fast.mail.ADDRESS.findall(text))

    def mail_people(self):
        """Whose address may go into "To": one the person typed in this
        session, or one «ذاكرتي» holds. An address that was only heard (the
        voice model spelled one out of a name on 0.9.13) is never one."""
        return _People(self.fast_mine(), self.typed_addresses)

    def mail_draft_now(self):
        """(subject, text) of a message opened in the last DRAFT_S seconds
        without a receiver, or None."""
        d = self.mail_draft
        return d[1:] if d is not None and 0 <= self.clock.now() - d[0] <= DRAFT_S else None

    def mail_opened(self, new):
        """The compose page for `new` is open."""
        if new.address:
            self._fast_write(self.fast_mine().wrote_to, new.address)
            self.mail_draft = None
        elif new.subject or new.body:
            self.mail_draft = (self.clock.now(), new.subject, new.body)

    def _mine_keep(self, text, entry):
        """The reply to "لما أقول X أقصد Y": kept, or why not, in words."""
        ar = arabic(text)
        mine = self.fast_mine()
        if entry["kind"] == "person":
            if entry["mean"].lower() not in self.typed_addresses:
                return (
                    "ما حفظت العنوان: سمعته وما شفته مكتوب، والحرف الواحد يغيّره. اكتبه بيدك مرة: "
                    f"ايميل {entry['say']} هو، وبعده العنوان. أو اكتبه في صفحة ذاكرتي."
                    if ar
                    else "I did not keep the address: I only heard it, and one wrong letter changes it. Type it once: "
                    f"{entry['say']}'s email is, then the address. Or write it on the My memory page."
                )
            why = mine.add(entry)
            if why == fast.mine.TAKEN:
                why = mine.edit(entry, entry)
            if not why:
                return (
                    f"حفظت في ذاكرتي: ايميل «{entry['say']}» هو {entry['mean']}. قل: اكتب ايميل ل{entry['say']}."
                    if ar
                    else f"Kept in My memory: {entry['say']}'s email is {entry['mean']}. Say: write an email to {entry['say']}."
                )
            if why == fast.mine.FULL:
                return "ذاكرتي امتلت. احذف شي منها أول." if ar else "My memory is full. Delete something from it first."
            return "ما حفظت شي. اكتبها كذا: ايميل سامي هو، وبعده العنوان." if ar else "Nothing was kept."
        why = mine.add(entry)
        if why == fast.mine.TAKEN:
            why = mine.edit(entry, entry)  # said again with a new meaning: the new one
        said = entry.get("say") or fast.mine.KINDS[entry["what"]][0]
        if not why:
            return (
                f"حفظتها في ذاكرتي: لما تقول «{said}» تقصد «{entry['mean']}»."
                if ar
                else f"Kept in My memory: “{said}” means “{entry['mean']}”."
            )
        if why == fast.mine.RESERVED:
            return (
                f"«{said}» كلمة لها أمرها، ما أقدر أغيّر معناها."
                if ar
                else f"“{said}” is a command of its own; I cannot change what it means."
            )
        if why == fast.mine.FULL:
            return "ذاكرتي امتلت. احذف شي منها أول." if ar else "My memory is full. Delete something from it first."
        return (
            "ما حفظت شي. قلها كذا: لما أقول الشغل أقصد مجلد المشاريع."
            if ar
            else "Nothing was kept. Say it like: when I say work I mean the Projects folder."
        )

    def mine_hint_once(self):
        """For the planner: what the user's own words in this request mean."""
        hint, self.mine_hint = self.mine_hint, None
        return hint

    def _fast_rest(self, text, said, app, mode, decider, user, learn, phrases, linked=None):
        """`text` (the request, with the user's own words already read as
        what they mean) as a direct command, or None."""
        if (name := fast.teach.watch(text)) is not None:
            ar = arabic(text)
            plan = fast.Plan(
                (f"window teach {quote(name)}" if name else "window teach",),
                "وضع التعليم" if ar else "teach mode",
                kind="teach",
                id="teach",
            )
            return self._run_plan(said, plan, mode, decider, user, False)
        if fast.teach.opens_page(text):
            label = "فتح دروسي" if arabic(text) else "open My lessons"
            plan = fast.Plan(("window lessons",), label, kind="teach", id="lessons")
            return self._run_plan(said, plan, mode, decider, user, False)
        if (timed := fast.later.split(text)) is not None and (halves := self._timed(timed, app)) is not None:
            # "شغل البلوتوث دقيقتين ثم قفله": the first half now, the second
            # on a timer. Nothing waits, and no model plans time.
            now, then = halves
            ar = arabic(text)
            when = fast.later.spoken(timed.seconds, ar)
            self.later_add(timed.seconds, then, then.label)
            if now is None:
                return self.start_reply(
                    text, f"تمام، بعد {when}: {then.label}." if ar else f"OK, in {when}: {then.label}.", user=user
                )
            label = f"{now.label}، وبعد {when}: {then.label}" if ar else f"{now.label}; in {when}: {then.label}"
            return self._run_plan(said, replace(now, label=label, more=True), mode, decider, user, False)
        if (page := fast.own.page(text)) is not None:
            # Its own name is its own window, never a program to look for.
            label = fast.own.LABELS[page][0 if arabic(text) else 1]
            return self._run_plan(
                said, fast.Plan((f"window {page}",), label, kind="teach", id=page), mode, decider, user, False
            )
        if (way := self._shown_way(text)) is not None:
            return self._run_plan(said, way, mode, decider, user, False)
        if fast.choices.is_ask_again(text):
            self._fast_write(phrases.ask_profiles)
            self._fast_write(self.fast_mine().forget_picks, "profile")
            return self.start_reply(
                text,
                "تمام، بسألك عن البروفايل كل مرة." if arabic(text) else "OK, I will ask which profile every time.",
                user=user,
            )
        if (question := self._channel_question(text)) is not None:
            return self.start_question(said, question, user=user)
        plan, why = self._fast_plan(text, app, phrases)
        done = self.fast_done
        if done is not None and 0 <= self.clock.now() - done[0] <= TARGET_S and not phrases.blocked(fast.key_of(text)):
            plan = fast.again(text, fast.levels.about(done[1]), done[1]) or plan
        if plan is None:
            intent = instant.match(
                text, last_scroll=self.last_scroll, now=self.clock.now(), platform=self.platform, app=app
            )
            if intent is not None and (
                intent.kind != "open" or "://" in intent.text or intent.text.startswith("mailto:")
            ):
                return None  # start() runs it
            action, how = self.linked(text, *linked) if linked else (None, "")
            if action is not None and how == fast.RUN:
                # The model knows the wording, the code knows the command: it
                # runs like any other, and its words are not learned from this.
                log(f"fast command: linked to {action.id!r}")
                return self._run_plan(said, self._known_plan(action, said), mode, decider, user, False)
            if action is not None and how == fast.ASK and self.open_question is None:
                return self.start_question(said, self.ask_near(said, action), user=user)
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
        if plan is None and (question := self._near_question(text, said, app, phrases)) is not None:
            return self.start_question(said, question, user=user)
        if plan is None:
            log(f"fast command: none ({why})")
            if (hint := freehand_hint(text)) and not self.mine_hint:
                self.mine_hint = hint
            return None
        if any(line.startswith("numbers ") for line in plan.lines) and not self.can_number():
            return None
        return self._run_plan(said, plan, mode, decider, user, learn)

    def _fast_plan(self, text, app, phrases):
        """`fast.plan` with what this session knows: one place, so the voice's
        question "is this a known command?" (`fast_knows`) and the run itself
        read the request the same way."""
        return fast.plan(
            text,
            platform=self.platform,
            phrases=phrases,
            front_app=app,
            last=self.fast_last(),
            people=self.mail_people(),
            draft=self.mail_draft_now(),
            recording=self.recording,
        )

    def fast_knows(self, text) -> bool:
        """`text` is one direct command the code reads without a model, right
        now. For the voice path (live/agent.py): the person's own words are
        run when the voice model answered them without sending anything.
        Only the catalogue, their own taught words and the client's state:
        never an answer to a question that is open, a correction, or what
        would be tried and handed to the model."""
        if not self.fast_windows() or not isinstance(text, str) or not text.strip():
            return False
        if self.fast_choice is not None or self.open_question is not None:
            return False
        if self.fast_correction(text) is not None:
            return False
        if fast.own.asks_clock(text):
            return True  # read from the PC's clock (`tell_time`)
        phrases = self.fast_phrases()
        text = phrases.meaning(fast.key_of(text)) or text
        front = self.state.get("frontmost_app")
        app = self.target_app or (front if isinstance(front, str) else None)
        plan, _ = self._fast_plan(text, app, phrases)
        return plan is not None and not any(line.startswith("numbers ") for line in plan.lines)

    def _timed(self, timed, app):
        """(what runs now or None, what runs later) for a request with a time
        in it; None when either half is not a command this path knows for
        sure (the planner is then told it cannot keep time: see `timed_hint`)."""

        def plan(words, last):
            p, _ = fast.plan(words, platform=self.platform, front_app=app, last=last)
            return None if p is None or p.scroll or p.kind in ("learned", "numbers") else p

        now = plan(timed.now, self.fast_last()) if timed.now else None
        if timed.now and now is None:
            return None
        if timed.then:
            then = plan(timed.then, (now.target if now else None) or self.fast_last())
        else:
            back = fast.later.opposite(now.lines) or fast.undo.reverse(now.lines)
            label = fast.speak.step(back[0], True) if back and len(back) == 1 else "إرجاعه"
            then = fast.Plan(tuple(back), label, kind="undo", id="later") if back else None
        return None if then is None else (now, then)

    def _run_plan(self, text, plan, mode, decider, user, learn):
        lines = fast.choices.with_saved(plan.lines, self.fast_phrases().profiles())
        plan = replace(plan, lines=lines)
        return self.start_fast(text, plan, mode, decider, user=user, learn=learn)

    def _fast_undo(self, text):
        """The plan that takes the last fast command back, when asked to: or
        what to say when taking it back would delete something."""
        if not self.fast_ops:
            return None
        op = self.fast_ops[-1]
        t, lines = op.t, op.lines
        if self._undo_t is not None:
            t = max(t, self._undo_t)  # right after our undo: one step further back
        if (name := fast.undo.new_folder(lines)) and fast.undo.asked(text, self.clock.now() - t):
            return (
                f"آخر شي سويته هو مجلد «{name}». التراجع عنه يعني أحذفه، فاحذفه أنت لو ما تبيه."
                if arabic(text)
                else f"The last thing I did was make the folder “{name}”. Taking that back means deleting it, "
                "so delete it yourself if you do not want it."
            )
        if not fast.undo.asked(text, self.clock.now() - t):
            return None
        if (back := op.back) is None:
            # Keys and text in a program are that program's to undo (Ctrl+Z,
            # as before). Anything else: said plainly, never promised.
            return None if op.why == fast.undo.APPS else fast.undo.cannot(op, arabic(text))
        return fast.Plan(
            back,
            "تراجع" if arabic(text) else "undo",
            kind="undo",
            id="undo",
            key=fast.key_of(text),
            clears_target=False,
        )

    # ------------------------------------------------- a text to write
    def prepare_writing(self, b, request):
        """`b` is about to plan `request`. When it asks for a text, the model
        gets that text's template and what the person keeps about their
        people and style, and room for a long reply (writing.py)."""
        earlier = self.answered[0]
        kind = writing.kind_of(request) or writing.kind_of(earlier)
        if not kind or b.cfg.guide or not self.fast_windows():
            return
        whole = f"{earlier} {request}".strip()
        place = writing.where(request) or writing.where(earlier)
        if not place and kind == writing.MESSAGE:
            place = writing.EMAIL if fast.mail.kept(self.mail_people(), fast.mail.receiver(whole)) else ""
        b.job.writing = kind
        b.cfg.max_tokens = max(b.cfg.max_tokens, writing.MAX_TOKENS)
        hints = [writing.guide(kind, place), writing.about(whole, self._notes())]
        for hint in filter(None, hints):
            b.hints.append(hint)
            b.private_hints.append(hint)

    def _notes(self) -> list[str]:
        """What the person keeps in «ذاكرتي» in their own words, while
        Memory is on."""
        if not getattr(self.cfg, "memory", False) or not getattr(self.cfg, "data_dir", ""):
            return []
        from ..live.memory import Memory

        try:
            return Memory.in_data_dir(self.cfg.data_dir).about_the_user()
        except Exception as exc:  # noqa: BLE001 - a broken memory file never stops a job
            log(f"notes not read: {type(exc).__name__}")
            return []

    def _channel_question(self, text):
        """ "WhatsApp or email?", asked once: a message to a person, no app
        named, and no address kept for them. None: nothing to ask."""
        if writing.where(text) or self.mail_draft_now() is not None:
            return None
        name = fast.mail.receiver(text)
        if not name or fast.mail.kept(self.mail_people(), name):
            return None
        q = "واتساب ولا إيميل؟" if arabic(text) else "WhatsApp or email?"
        self.last_fast = None  # "لا" now answers the question; it corrects nothing
        self.note_question(text, q, CHANNEL)
        log("a message with no app named; the user is asked where it goes")
        return q

    def _channel_answered(self, up, text) -> tuple[str, str, bool] | None:
        """`answered_in_words` for "WhatsApp or email?": the message again
        with its app named. None for anything else (`_near_answer` reads it)."""
        if not 0 <= self.clock.now() - up.t <= up.lasts:
            return None
        request, ar = up.request, arabic(up.request)
        if fast.choices.is_cancel(text):
            self.open_question = None
            return text, "تمام، ما كتبت شي." if ar else "OK, nothing was written.", False
        if len(fast.words(text)) > 5 or writing.kind_of(text):
            return None
        place = writing.where(text)
        if not place:
            two = fast.choices.Choice("app", ("واتساب", "إيميل"), "", (), text=request)
            place = {"واتساب": writing.CHAT, "إيميل": writing.EMAIL}.get(fast.choices.answer(two, text) or "", "")
        if not place:
            return None
        self.open_question = None
        if place == writing.EMAIL:
            return f"في الجيميل {request}" if ar else f"in Gmail {request}", "", False
        app = text.strip(" .،,!؟?") if writing.where(text) else "واتساب" if ar else "WhatsApp"
        whole = f"في {app.removeprefix('في ')}، {request}" if ar else f"in {app.removeprefix('in ')}, {request}"
        return whole, "", False

    # ------------------------------------------------ "do you mean ...?"
    def _near_question(self, text, said, app, phrases):
        """One short question instead of a guess: a short request that is
        nearly a built-in command ("do you mean ...?"), or one word that
        does not say what to open or write. None: the planner's job."""
        if self.open_question is not None:
            return None  # these words may answer that question
        if writing.kind_of(text) and len(fast.words(text)) > 2:
            return None  # "write a whole email to the client" says what to write
        ar = arabic(said)
        if (verb := fast.lacks_object(text)) is not None:
            q, about, waits = fast.ask_what(verb, ar), "", "name" if verb == "open" else TEXT
        else:
            key = fast.key_of(text)
            if phrases.blocked(key):
                return None
            near = fast.nearest(text, fast.files.is_browser(app or ""))
            if near is None:
                return None
            return self.ask_near(said, near)
        self.last_fast = None  # "لا" now answers the question; it corrects nothing
        self.note_question(said, q, waits, about)
        log("fast command: not clear enough; the user is asked")
        return q

    @staticmethod
    def near_words(said, action) -> str:
        return f"تقصد «{action.label}»؟" if arabic(said) else f"Do you mean “{action.said(False)}”?"

    def ask_near(self, said, action) -> str:
        """The question "do you mean ...?" about a fixed command, noted: a
        yes runs it (`_near_answer`)."""
        q = self.near_words(said, action)
        self.last_fast = None  # "لا" now answers the question; it corrects nothing
        self.note_question(said, q, "yes", action.id)
        log(f"fast command: may be {action.id!r}; the user is asked")
        return q

    def linked(self, text, command, sure):
        """What comes of a model's word that `text` means the fixed command
        `command` (fast/plan.py `link`)."""
        if self.fast_phrases().blocked(fast.key_of(text)):
            return None, "the user said that these words mean something else"
        front = self.state.get("frontmost_app")
        app = self.target_app or (front if isinstance(front, str) else "")
        return fast.link(text, command, bool(sure), fast.files.is_browser(app))

    @staticmethod
    def _known_plan(action, said, **more):
        """A fixed command as a plan for the request `said`."""
        return fast.Plan(
            action.lines,
            action.label,
            kind="action",
            id=action.id,
            key=fast.key_of(said),
            scroll=action.scroll,
            clears_target=True,
            **more,
        )

    def _near_answer(self, text):
        """What an answer to `_near_question` does: a Plan, a reply, or None
        when `text` is a new request (the planner still hears the question)."""
        up = self.open_question
        if up is not None and up.waits == NOT_IT:
            self.open_question = None  # it was about the request before this one
            return None
        if up is None or not up.waits or not 0 <= self.clock.now() - up.t <= QUESTION_S:
            return None
        self.open_question = up._replace(waits=NOT_IT)  # asked once: other words are a new request
        said, about = up.request, up.about
        ar = arabic(said) or arabic(text)
        if fast.choices.is_cancel(text):
            self.open_question = None
            if about:
                self._fast_write(self.fast_phrases().block, fast.key_of(said))  # not asked again right away
            return "تمام، ما سويت شي." if ar else "OK, nothing was done."
        if up.waits == CHANNEL:
            return None
        if not about:
            # "افتح" ... "كروم": both together are the request.
            verb = fast.clean(said).written[0]
            front = self.state.get("frontmost_app")
            app = self.target_app or (front if isinstance(front, str) else None)
            whole = f"{verb} {text}"
            if self._fast_plan(text, app, self.fast_phrases())[0] is not None:
                return None
            plan, _ = self._fast_plan(whole, app, self.fast_phrases())
            if plan is not None:
                self.open_question = None
                return replace(plan, request=whole)
            return None
        if not fast.is_yes(text):
            return None
        self.open_question = None
        action = next(a for a in fast.catalog.ACTIONS if a.id == about)
        return replace(self._known_plan(action, said), key="", request=said, means=(said, action.said(arabic(said))))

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
        if fast.choices.wants_all(c, text):
            # One question with their names on the screen, then all of them.
            return fast.Plan(
                (*(fast.choices.line_for(c, o) for o in c.options), *c.rest),
                "إغلاق النوافذ كلها" if arabic(c.text) or arabic(text) else "close all the windows",
                kind="close_all",
                id="close_all",
                clears_target=True,
                request=c.text,
                resume=not self.answer_finishes(c, c.line),
            )
        option = fast.choices.answer(c, text)
        if option is None:
            return None
        if option not in c.options:
            # A name in other letters, or a new request that looks like one.
            hit, _ = fast.plan(text, platform=self.platform, front_app=app, last=self.fast_last())
            if hit is not None:
                return None
        line = fast.choices.line_for(c, option)
        told = ""
        about = fast.choices.asked_about(c)
        if about and option in c.options and self.fast_mine().answered(c.kind, about, option):
            # The same answer twice: it is not asked a third time.
            told = (
                f"حفظت في ذاكرتي: «{about}» يعني «{option}»، وما أسألك عنه مرة ثانية. تقدر تغيره من صفحة ذاكرتي."
                if arabic(c.text) or arabic(text)
                else f"Kept in my memory: “{about}” means “{option}”. I will not ask again; change it on the memory page."
            )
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
            told=told,
            request=c.text,
            resume=not self.answer_finishes(c, line),
        )

    def learned_pick(self, choice):
        """The answer the person gave twice to this very question, when it is
        still one of the choices; None asks."""
        about = fast.choices.asked_about(choice)
        pick = self.fast_mine().pick_for(choice.kind, about) if about else None
        return pick if pick is not None and pick["mean"] in choice.options else None

    async def settle_choice(self, b, t, result):
        """A model's job that ended on "which one?" (job.asking): the same
        mechanism as a direct command's. The answer the person gave twice
        before runs now, by the code; otherwise the question is put, and
        `_fast_answer` reads the answer. (brain, result, the code asked)."""
        from .session import NoModel

        if result.status == "asked" and b.job.asking is None and b.job.near is not None:
            near, b.job.near = b.job.near, None
            question = self.ask_near(t.title, near)
            self.asked.add(t.id)
            await self.emit("say", text=question)
            result.summary = question
            return b, result, True
        for resumed in range(3):
            choice, b.job.asking = b.job.asking, None
            if result.status == "asked" and b.job.missing:
                # Something only the user can say (Job.missing).
                self.asked.add(t.id)
                self.note_question(t.title, result.summary, TEXT)
                await self.emit("say", text=result.summary)
                return b, result, True
            if result.status != "asked" or choice is None:
                return b, result, False
            pick = self.learned_pick(choice) if resumed < 2 else None
            again = None
            if pick is not None:
                line = fast.choices.line_for(choice, pick["mean"])
                again = self.brain(model=NoModel())
                again.job = b.job
                await again.raw([line])
            if again is None or again.refused is not None or any(m.extra.get("error") for m in again.timings):
                # Nothing remembered, or it does not work now: the person says.
                question = self.ask_choice(t, choice)
                await self.emit("say", text=question)
                result.status, result.summary = "asked", question
                return b, result, True
            self._fast_write(self.fast_mine().used, [pick])
            if self.answer_finishes(choice, line):
                b.confirmed.extend(again.confirmed)
                result.status, result.summary = "done", "; ".join(again.confirmed)
                return b, result, False
            hint = RESUME_HINT.format(
                request=choice.text[:300], how="they chose it before", answer=pick["mean"][:120], ran=line[:300]
            )
            b = self.planning = self.brain(planning=True)
            b.job = again.job
            b.hints.append(hint)
            b.private_hints.append(hint)
            self.prepare_writing(b, choice.text)
            result = await b.run(choice.text)
        return b, result, False

    async def ask_to_go_on(self, t, b, request, told):
        """A long job stopped by itself: the user hears where it stands, and a
        yes, or "كمل", goes on with it from the same place."""
        self.paused_job = (self.clock.now(), request, b.job)
        self.last_fast = None  # "لا" now answers the question; it corrects nothing
        self.asked.add(t.id)
        self.note_question(request, told)
        log(f"job paused: {b.job.paused}, {len(b.job.filled)} field(s) filled")
        await self.emit("say", text=told)

    def goes_on_with(self, text):
        """((request, its record), "") when `text` tells a paused job to go
        on, (None, reply) when it says no, None for any other request."""
        up = self.paused_job
        if up is None:
            return None
        t, request, job = up
        waited = self.clock.now() - t
        asked = job.paused == "long" and 0 <= waited <= QUESTION_S
        if 0 <= waited <= WAY_WAITS_S and (fast.ways.goes_on(text) or asked and fast.is_yes(text)):
            self.paused_job = self.open_question = None
            return (request, job), ""
        if asked and (is_stop(text) or fast.choices.is_cancel(text) or fast.is_yes_or_no(text)):
            self.paused_job = self.open_question = None
            return None, "تمام، وقفت هنا." if arabic(request) or arabic(text) else "OK, I stopped here."
        self.paused_job = None  # another request: the screen is not that job's any more
        return None

    @staticmethod
    def go_on_hint(job) -> str:
        have = "; ".join(f"{k}: {v}" for k, v in job.filled.items())[:600]
        return (
            "This job was already under way, and the user said to go on with it. Go on from what the screenshot shows: "
            "do not start over, and open nothing again."
            + (f" Filled in already, read from the page: {have}." if have else "")
        )

    def answer_finishes(self, choice, line) -> bool:
        """Is the request done once `line`, the refused line with the name
        picked, has run? Decided by the request's own words."""
        if not choice.open_ended:
            return True  # a direct command: its other lines came with it (`rest`)
        p = parse_line(line)
        if p is not None and getattr(p, "verb", "") == "window":
            return fast.finishes(choice.text, p.args["action"])
        searched = p is not None and getattr(p, "verb", "") == "open" and " search " in str(p.args["text"])
        if choice.kind == "profile" and searched and fast.opens_and_searches_only(choice.text, platform=self.platform):
            return True  # the browser, its profile and the search: all of it is in that one line
        hit = fast.plan(choice.text, platform=self.platform)[0] or fast.attempt(choice.text, platform=self.platform)
        return hit is not None and len(hit.lines) == 1 and hit.lines[0].startswith("open ")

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
        ar = arabic(t.title)
        left = [fast.speak.step(c, ar) for c in b.refusals]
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
                if line in (fast.NUMBERS, fast.NO_NUMBERS) or (batch and fast.LATEST in line):
                    break
                if fast.LATEST in line:
                    # The file Windows found a line ago, by its exact name.
                    if b.job.found is None:
                        return done
                    line = line.replace(fast.LATEST, b.job.found[0])
                    b.gate.asked_for |= {line}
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
        if reply and reply.get("unread") is True:
            return _slow_window(ar)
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
        if reply and reply.get("unread") is True:
            raise instant.InstantError(_slow_window(arabic(run.text) or bool(up and up[2])))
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
    def _fast_learned(self, text):
        """The reply to "what did you learn from me?" and "forget the phrase
        X": from the file, never from a model's memory."""
        ar = arabic(text)
        phrases = self.fast_phrases()
        if fast.teach.asks_what(text):
            have = phrases.items()
            said = [
                f"«{e['text']}» يعني: {e['means']}" if ar else f"“{e['text']}” means: {e['means']}"
                for e in have["taught"]
            ]
            own = [f"«{e['text']}»" if ar else f"“{e['text']}”" for e in have["learned"]]
            shown = []
            if self.cfg.memory and getattr(self.cfg, "data_dir", ""):
                from ..live.memory import Memory

                ways = Memory.in_data_dir(self.cfg.data_dir).load()["ways"]
                shown = [f"«{w['name']}»" if ar else f"“{w['name']}”" for w in ways if w.get("shown")]
            if not (said or own or shown):
                return "ما تعلمت شي للحين." if ar else "Nothing so far."
            heads = (
                ("علمتني بالكلام", "وريتني كيف أسوي", "وصرت أنفذها أسرع")
                if ar
                else ("You told me", "You showed me", "I now do these faster")
            )
            out = []
            for head, names in zip(heads, (said, shown, own), strict=True):
                if names:
                    more = f" (+{len(names) - 8})" if len(names) > 8 else ""
                    out.append(f"{head}: {'، '.join(names[-8:]) if ar else ', '.join(names[-8:])}{more}.")
            return " ".join(out)
        what = fast.teach.forgets(text)
        if what is None:
            return None
        if not what:
            return (
                "أي أمر أنساه؟ قل: انسى أمر، وبعدها اسمه." if ar else "Which one? Say: forget the phrase, and its name."
            )
        gone = phrases.drop(what)
        if len(gone) == 1:
            return f"نسيت «{gone[0]}»." if ar else f"Forgotten: “{gone[0]}”."
        if gone:
            names = "، ".join(f"«{g}»" for g in gone[:5])
            return f"فيه أكثر من واحد: {names}. قل اسمه كامل." if ar else f"Several fit: {names}. Say its full name."
        return f"ما عندي أمر محفوظ باسم «{what}»." if ar else f"I have no saved phrase named “{what}”."

    def _save_lesson(self, key, phrase, meaning):
        self.teach_pending = None
        self._fast_write(self.fast_phrases().teach, key, phrase, meaning)

    def _slower(self, phrase, meaning) -> bool:
        """The phrase is a fast command, and its new meaning is not: "open
        Outlook" taught as "go to the desktop and type Outlook" took 31
        seconds instead of 2.6 (0.9.9 live test)."""

        def quick(t):
            return fast.plan(t, platform=self.platform)[0] is not None

        return quick(phrase) and not quick(meaning)

    def _fast_keep(self, text):
        """The reply when `text` says to save the lesson that waits."""
        up = self.teach_pending
        if up is None:
            return None
        w = [x for x in fast.clean(text).folded if x not in ("كذا", "ايوه", "نعم", "it", "yes")]
        if len(w) != 1 or w[0] not in _SAVE_IT or not 0 <= self.clock.now() - up[0] <= QUESTION_S:
            return None
        _, phrase, meaning = up
        self._save_lesson(fast.key_of(phrase), phrase, meaning)
        return f"تعلمت: «{phrase}» يعني: {meaning}." if arabic(phrase) else f"Learned: “{phrase}” means: {meaning}."

    # ----------------------------------------------- jobs the user showed
    def _shown_way(self, text):
        """The plan of a job the user did once in teach mode, asked for by
        its name; or the rest of one that waited for a password."""
        up = self.way_left
        if up is not None:
            if fast.ways.goes_on(text) and 0 <= self.clock.now() - up[0] <= WAY_WAITS_S:
                self.way_left = None
                return fast.Plan(up[2], up[1], kind="way", id="way")
        if not self.cfg.memory or not getattr(self.cfg, "data_dir", "") or not self.can_number():
            return None
        from ..live.memory import Memory

        way = fast.ways.named(text, Memory.in_data_dir(self.cfg.data_dir).load()["ways"])
        if way is None:
            return None
        self.way_left = None
        return fast.Plan(tuple(way["steps"]), way["name"], kind="way", id="way")

    def _names_a_way(self, text):
        """Is `text` the name of a job the user showed? Changes nothing."""
        if not self.cfg.memory or not getattr(self.cfg, "data_dir", ""):
            return False
        from ..live.memory import Memory

        return fast.ways.named(text, Memory.in_data_dir(self.cfg.data_dir).load()["ways"]) is not None

    async def run_way(self, b, name, steps, ar):
        """Do the steps in order; each control is looked up by its name just
        before. (how many worked, None | "asked" | why the next one could
        not be done)."""
        for i, step in enumerate(steps):
            if step.startswith("say "):
                # The user types the password; the rest waits for "continue".
                if rest := tuple(steps[i + 1 :]):
                    self.way_left = (self.clock.now(), name, rest)
                ask = (
                    "وصلت لكلمة السر. اكتبها أنت" + ("، وبعدها قل: كمّل." if rest else ".")
                    if ar
                    else "This needs your password. Type it yourself" + (", then say: continue." if rest else ".")
                )
                await self.emit("say", text=ask)
                self.tasks.note(ask, self.current)
                return i, "asked"
            line = step
            if (on := fast.ways.target(step)) is not None:
                line = await self._way_line(b, *on)
                if line is None:
                    return i, f"step_not_found: {step}. Steps the user showed that are left: " + " | ".join(steps[i:])
            before = len(b.timings)
            await b.raw([line])
            if len(b.timings) == before:
                return i, None  # stopped
            for m in b.timings[before:]:
                if m.extra.get("verdict") == "deny":
                    return i, None
                if error := m.extra.get("error"):
                    return i, f"{error}. Steps the user showed that are left: " + " | ".join(steps[i:])
        return len(steps), None

    async def _way_line(self, b, verb, what, rest):
        """`press #12` for `click @"Save button"`, once it is on the screen."""
        until = self.clock.now() + FIND_S
        while True:
            reply = await self.ax_reply(3.0)
            table = None
            if reply and reply.get("table"):
                try:
                    data = {k: reply.get(k) for k in ("table", "frame", "elements")}
                    table = parse_table(data | {"frame_seq": 2**31 - 1})
                except ValueError as exc:
                    log(f"shown job: {exc}")
            frame = self.ring.newest()
            if table is not None and frame is not None and table.fits(frame.width, frame.height):
                n = fast.ways.find(what, table)
                if n is not None:
                    b.elements = ElementStore()
                    b.elements.put(table)
                    if verb == "click":
                        return f"press #{n}"
                    el = table.get(n)
                    at = f"{el['x'] + el['w'] // 2} {el['y'] + el['h'] // 2}"
                    return f"double {at}" if verb == "double" else f"scroll {at} {rest}"
            if self.clock.now() >= until:
                return None
            await asyncio.sleep(0.4)

    def _teach(self, text, phrase, meaning, user):
        phrases = self.fast_phrases()
        key = fast.key_of(phrase)
        ar = arabic(text)
        if not key or key == fast.key_of(meaning):
            return None
        if self._slower(phrase, meaning):
            self.teach_pending = (self.clock.now(), phrase, meaning)
            return self.start_reply(
                text,
                f"«{phrase}» أعرفها وأسويها مباشرة بدون خطوات، فخليتها على السريعة وما غيّرتها. "
                "إذا تبي خطواتك أنت بدالها، قل: احفظها."
                if ar
                else f"I already do “{phrase}” at once, without steps, so I kept the fast way and changed nothing. "
                "If you want your own steps instead, say: save it.",
                user=user,
            )
        self._save_lesson(key, phrase, meaning)
        log("fast command: a phrase was taught")
        if phrases.path is None:
            tail = (
                " (لهالجلسة فقط: شغّل الذاكرة من الإعدادات عشان أحفظها.)"
                if ar
                else " (For this session only: turn Memory on in Settings to keep it.)"
            )
        else:
            tail = ""
        reply = f"تعلمت: لما تقول «{phrase}» بسوي: {meaning}." if ar else f"Learned: “{phrase}” now means: {meaning}."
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

    def start_question(self, text, question, user=False):
        """A task that only asks: its answer comes before whatever waits."""
        started = self.start_reply(text, question, user=user)
        self.asked.add(started["task_id"])
        return started

    async def _reply(self, t, reply):
        await self.publish_tasks()
        if asyncio.iscoroutine(reply):
            reply = await reply
        await self.emit("say", text=reply)
        self.tasks.note(reply, t.id)
        self.jobs.of(t.id, t.title).end("said")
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
        if choice is not None and (pick := self.learned_pick(choice)) is not None:
            from .session import NoModel

            again = self.brain(model=NoModel())  # the refusal ended this one's turn
            again.job = b.job
            await again.raw([fast.choices.line_for(choice, pick["mean"]), *choice.rest])
            b.confirmed[:] = again.confirmed
            b.refused = again.refused
            b.unproven[:] = again.unproven
            if again.refused is None and not any(m.extra.get("error") for m in again.timings):
                self._fast_write(self.fast_mine().used, [pick])
                return "ran"
            return None
        if choice is not None:
            await self.emit("say", text=self.ask_choice(t, choice))
            return "asked"
        if code == "window_not_found" and run.plan.fallback and failed in run.plan.lines:
            fallback = fast.choices.with_saved(run.plan.fallback, self.fast_phrases().profiles())
            from .session import NoModel

            again = self.brain(model=NoModel())  # the refusal ended this one's turn
            again.job = b.job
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
            again.job = b.job
            await again.raw(["window undo_files"])
            b.confirmed[:] = again.confirmed
            b.refused = again.refused
            return "ran" if again.refused is None else None
        if code == "save_folder":
            # Only the user can say another name.
            q = fast.speak.why(error, "", arabic(run.text))
            self.note_question(run.text, q)
            await self.emit("say", text=q)
            return "asked"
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
        """The planner does the task a fast command could not, told what ran.
        `error` RESUMES: nothing failed; an answer ran in the middle of a
        job, and the job goes on with the request it began with."""
        ran = [e for e in b.confirmed if e.endswith(" (ok)")]
        if error is RESUMES:
            self.resumes[t.id] = run.plan.request
            while len(self.resumes) > 32:
                self.resumes.pop(next(iter(self.resumes)))
            hint = RESUME_HINT.format(
                request=run.plan.request[:300],
                how="they answered",
                answer=t.title[:120],
                ran="; ".join(ran)[:400],
            )
        else:
            hint = (
                f"A quick try at this task stopped: the PC answered {str(error)[:1500]!r}. "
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
