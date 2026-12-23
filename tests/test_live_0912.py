"""From the live test of 0.9.12 on a real PC (project notes: live-test-0.9.12).

Three things kept it from customers: a folder "deleted" with the Delete key on
whatever was selected, a message "sent" that was filled in wrongly and never
sent, and "done" said before the job had ended. Each is pinned here, with the
smaller findings of the same test. Names and addresses are invented.
"""

import time
from urllib.parse import parse_qs, urlsplit

import pytest

from windolive import fast
from windolive.brain.loop import UNSEEN_SEND, honest_done
from windolive.commands import Rejected, parse_line
from windolive.fast import mail, named, speak, undo
from windolive.fast.matcher import clean
from windolive.live.agent import LiveEvent
from windolive.providers import fallback
from windolive.providers.base import ProviderError
from windolive.providers.fallback import FallbackProvider
from windolive.safety import plain
from windolive.safety.gate import BINS_FILE, SafetyGate

from test_fast_flow import PROFILES, play
from test_live_0910 import VOICE, live
from test_provider_fallback import Hangs, Stub, run


def lines(said, **kw):
    plan, _ = fast.plan(said, platform="windows", **kw)
    return plan and plan.lines


# ------------------------------------------------------------------ delete


@pytest.mark.parametrize(
    ("said", "target"),
    [
        ("احذف مجلد التجربة", "Files/التجربة"),
        ("احذف مجلد التجربة من سطح المكتب", "Desktop/التجربة"),
        ("امسح ملف التقرير من التنزيلات", "Downloads/التقرير"),
        ("احذف التجربة نهائيا من سطح المكتب", "Desktop/التجربة"),  # never for good: the bin
        ("delete the folder Trip from the desktop", "Desktop/Trip"),
    ],
)
def test_a_named_file_or_folder_is_deleted_by_its_name(said, target):
    assert lines(said) == (f'window delete_files "{target}"',)


@pytest.mark.parametrize(
    "said",
    [
        "احذف هذا الملف",  # the selection: seen first, by the model
        "احذف الملف",
        "امسح التجربة",  # "امسح" alone is said of text too
        "شيل الأيقونات اللي على سطح المكتب",
        "احذف الملف وفرغ السلة",
        "لا تحذف مجلد التجربة",
        "احذف الكلام اللي كتبته",
        "احذف رسالة sami@example.com",
    ],
)
def test_what_names_no_file_is_never_a_direct_delete(said):
    got = lines(said) or ()
    assert not any("delete_files" in l for l in got), got
    assert named.deletes(clean(said)) == "" or "delete_files" not in str(got)


def test_the_delete_line_needs_a_folder_and_a_name():
    assert parse_line('window delete_files "Desktop/Trip"').args["text"] == "Desktop/Trip"
    for bad in ('window delete_files "Desktop"', "window delete_files", 'window delete_files "Trip"'):
        assert isinstance(parse_line(bad), Rejected), bad


def test_a_delete_always_asks_once_by_the_name_and_says_where_it_goes():
    cmd = parse_line('window delete_files "Desktop/التجربة"')
    verdict = SafetyGate().rule_check(cmd)
    assert verdict.action == "confirm" and verdict.reason == BINS_FILE
    asked = plain.question(cmd, BINS_FILE, request="احذف مجلد التجربة من سطح المكتب")
    words = " ".join(str(x) for x in (asked if isinstance(asked, (tuple, list)) else [asked]))
    assert "التجربة" in words and "سطح المكتب" in words and "سلة المحذوفات" in words


def test_a_refused_delete_says_so_and_never_that_it_is_gone(monkeypatch):
    line = 'window delete_files "Desktop/التجربة"'

    async def script(pc):
        assert await pc.ask("احذف مجلد التجربة من سطح المكتب") == [line]
        assert pc.confirms, "asked before anything is deleted"
        told = " ".join(pc.said + pc.problems)
        assert "ما تم حذف" in told and "حذفت" not in told, told
        assert "تم حذف" not in told.replace("ما تم حذف", ""), told

    play(monkeypatch, script, {line: "files_missing: Desktop/التجربة"})


def test_no_asked_for_delete_runs_when_the_answer_is_no(monkeypatch):
    async def script(pc):
        pc.approve = False
        assert await pc.ask("احذف مجلد التجربة من سطح المكتب") == []
        assert len(pc.confirms) == 1

    play(monkeypatch, script)


def test_what_went_to_the_bin_comes_back_by_its_name():
    # 0.9.12 could only say "it is in the Recycle Bin". Since 0.9.15 Windows
    # puts it back by its name, and says so only when it has left the bin.
    o = undo.op(0.0, "احذف مجلد التجربة", ['window delete_files "Desktop/التجربة"'])
    assert o.back == ('window undelete "التجربة"',) and o.why is None
    assert speak.step('window delete_files "Desktop/التجربة"', True).startswith("حذف")


@pytest.mark.parametrize("keys", ["del", "shift+del", "delete"])
def test_the_model_never_deletes_a_named_folder_with_a_key(monkeypatch, keys):
    """«احذف مجلد التجربة» became Delete, then Shift+Delete, on whatever was
    selected, each with a yes, and "the folder is gone"."""
    line = 'window delete_files "Files/التجربة"'

    async def script(pc):
        ran = await pc.ask("ممكن لو سمحت تحذف لي مجلد التجربة اللي سويناه اليوم", wait=20)
        assert not any(l.startswith("press") for l in ran), ran
        assert ran == [line], ran

    built = play(monkeypatch, script, planner=[f"press {keys}\n", f'{line}\ndone "تم"\n'], decider="local")
    assert "delete_files" in str(built[1][-1])


# -------------------------------------------------------------------- mail


@pytest.mark.parametrize(
    ("said", "to", "subject", "body"),
    [
        ("اكتب جيميل جديد عنوانه تجربة ونص مرحبا", None, "تجربة", "مرحبا"),
        ("اكتب إيميل جديد عنوانه تجربة ونصه مرحبا", None, "تجربة", "مرحبا"),
        ("اكتب ايميل الى sami@example.com", "sami@example.com", None, None),
        (
            "ارسل ايميل الى سامي الأحمد sami@example.com وقل له مرحبا عندنا اجتماع",
            "sami@example.com",
            None,
            "مرحبا عندنا اجتماع",
        ),
        ("write an email to sami@example.com subject Hello body See you soon", "sami@example.com", "Hello", None),
    ],
)
def test_a_message_opens_filled_in_and_is_never_sent(said, to, subject, body):
    got = mail.compose(said)
    assert got is not None, said
    link, address, gmail = got
    q = parse_qs(urlsplit(link).query)
    assert link.startswith(mail.COMPOSE) and gmail and address == (to or "")
    assert q.get("to") == ([to] if to else None)
    if subject:
        assert q["su"] == [subject]
    if body:
        assert q["body"] == [body]
    assert mail.is_compose(link) and speak.step(f'open "{link}"', True) == "فتح رسالة جديدة"


@pytest.mark.parametrize(
    "said",
    [
        "اكتب ايميل الى sami@example.com واكتب له النص بقائمة افتراضية عن كيف نسلم موقع",  # made up: the model
        "اكتب ايميل عنوانه تجربة ونصه مرحبا وبعدين ارسله",  # a send is asked about, by the planner
        "اكتب ايميل لسامي وقل له نتقابل بكرة",  # who Sami is, is never guessed
        "اكتب ايميل",  # the catalogue's plain "new email"
        "اكتب مرحبا",
    ],
)
def test_what_is_not_plainly_a_message_to_fill_in_is_not_written_directly(said):
    assert mail.compose(said) is None


def test_done_never_says_a_message_was_sent():
    assert honest_done("تم إرسال الجيميل بنجاح") == UNSEEN_SEND[0]
    assert honest_done("The email was sent successfully") == UNSEEN_SEND[1]
    for kept in ("فتحت لك رسالة جديدة وما أرسلتها", "تم فتح التنزيلات", "I did not send it"):
        assert honest_done(kept) == kept


def test_the_voice_is_not_told_a_message_was_sent(monkeypatch):
    async def script(pc):
        await pc.ask("جهز لي رد حلو على آخر رسالة وصلتني في البريد", wait=20)
        assert "تم إرسال" not in " ".join(pc.said) + str(pc.s.describe(pc.s.tasks.recent(1)[0]))

    play(monkeypatch, script, planner='done "تم إرسال الجيميل بنجاح"\n', decider="local")


# ------------------------------------------------------------------- voice


def test_a_sentence_in_progress_is_not_cut_when_the_job_starts():
    """«أبشر، ببدأ أجهز الإيميل» stopped in the middle of a word."""

    async def go(s, agent, heard):
        await agent._on_event(VOICE)  # the voice began a sentence
        assert agent.replying and agent.spoke
        agent._watch(7)
        assert not agent.hush, "the sentence it is in is let through"
        await agent._on_event(VOICE)
        assert heard() == 2
        await agent._on_event(LiveEvent("turn_complete"))
        await agent._on_event(VOICE)  # a second sentence before the result
        assert heard() == 2 and agent.hush

    live(go)


def test_a_timed_job_is_not_called_done_when_only_its_first_half_ran(monkeypatch):
    """«سجل الشاشة 10 ثواني»: "تم تسجيل الشاشة" four seconds in."""
    from windolive.server.session import LATER_NOTE

    async def script(pc):
        assert await pc.ask("سجل الشاشة لمدة 10 ثواني") == ["window record_start"]
        notes = str(pc.s.describe(pc.s.tasks.recent(1)[0]))
        assert LATER_NOTE.strip() in notes, notes

    play(monkeypatch, script)


def test_the_prompt_has_the_voice_wait_for_the_answer():
    from windolive.live import agent

    assert "Call task FIRST" in agent.SMART_PROMPT and "before the tool has answered" in agent.SMART_PROMPT


# ------------------------------------------------------------------ models


def test_the_last_model_left_does_not_hang_the_turn(monkeypatch):
    """Every other model had failed and the last one said nothing: half a
    minute of silence."""
    monkeypatch.setattr(fallback, "ASK_ANOTHER_S", 0.02)
    monkeypatch.setattr(fallback, "ASK_ANOTHER_AGAIN_S", 0.02)
    monkeypatch.setattr(fallback, "GIVE_UP_S", 0.1)
    monkeypatch.setattr(fallback, "LONE_GIVE_UP_S", 0.1)
    p = FallbackProvider("a", ["b"], lambda s: Stub(s, ["HTTP 503 from x"] * 9) if s == "a" else Hangs(s))
    began = time.monotonic()
    with pytest.raises(ProviderError):
        run(p)
    assert time.monotonic() - began < 5


# ---------------------------------------------------------------- the rest


def test_a_choice_the_client_gave_back_is_never_made_by_the_model(monkeypatch):
    """Three profiles fit, the app said so, and the model opened another."""

    async def script(pc):
        ran = await pc.ask("ادخل على كروم بالبروفايل حقي وشوف لي آخر الطلبات في المتجر", wait=20)
        assert 'open "Chrome profile Kids"' not in ran, ran
        assert any(l.startswith("say") and "Work" in l and "Kids" in l for l in pc.lines), pc.lines

    play(
        monkeypatch,
        script,
        {'open "Chrome profile ?"': PROFILES},
        planner=[
            'open "Chrome profile ?"\n',
            'open "Chrome profile Kids"\n',
            'say "أي بروفايل تبغى: Work ولا mustafa ولا Kids؟"\ndone "سألته"\n',
        ],
        decider="local",
    )


@pytest.mark.parametrize(
    ("said", "want"),
    [
        ("افتح متصفح كروم بروفايل سامي", ('open "Chrome profile سامي"',)),
        ("أظهر نافذة متصفح إيدج", ('window front "Edge"',)),
        ("أغلق البلوتوث", ("window bluetooth_off",)),
        ("اغلاق البلوتوث", ("window bluetooth_off",)),
        ("أنشئ مجلد جديد اسمه التجربة", ('open "Desktop new folder التجربة"',)),
        ("وريني تسجيل الشاشة", ('open "last recording"',)),
        ("هات التنزيلات", ('open "Downloads"',)),
    ],
)
def test_requests_of_the_live_test_run_directly(said, want):
    assert lines(said) == want


def test_tabs_are_shown_in_a_browser_and_never_with_the_window_switcher():
    for said in ("وريني كل التبويبات", "وريني التبويبات كلها"):
        assert lines(said, front_app="chrome.exe") == ("press control+shift+a",), said
        assert "press cmd+tab" not in (lines(said) or ()) and "press win+tab" not in (lines(said) or ())


@pytest.mark.parametrize(
    "said", ["وش تتذكر عني", "وش تتذكر عني؟", "ايش اللي تعرفه عني", "what do you remember about me"]
)
def test_what_it_remembers_opens_the_memory_page(said):
    assert fast.own.page(said) is not None, said
