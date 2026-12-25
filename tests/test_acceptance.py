"""The release gate: eleven acceptance tests, one function each.

They are the table an outside architect gave for this app, word for word.
Each runs the brain against a scripted Windows app, with the network shut:
a model that is asked anything fails the test. They run on Linux and on
Windows in CI. What needs a real Windows desktop (a program that really
opens, a folder that is really there, a text really cut while it is typed)
is tested again in clients/windows/tests/e2e_windows.rs and
clients/core/tests/session_fake.rs, named in each test below.
"""

import asyncio

import test_fast_flow as flow
import test_queue as queue
from test_instant import ack, send

from windolive.server.queue_session import MAX_WAITING


def test_01_open_chrome_runs_without_any_model(monkeypatch):
    """افتح Chrome: opens with no AI call. The network is shut here, so a
    model call would fail the request. (Real Windows: e2e
    `acceptance_a_program_really_opens_by_its_name`.)"""

    async def script(pc):
        assert await pc.ask("افتح كروم") == ['open "Chrome profile ?"']
        pc.later()
        assert await pc.ask("open Chrome") == ['open "Chrome profile ?"']
        assert pc.problems == []

    flow.play(monkeypatch, script)


def test_02_a_folder_named_projects_is_made(monkeypatch):
    """أنشئ مجلداً باسم Projects: one native line, and "done" only when the
    app said the folder is there. (Real Windows: e2e
    `acceptance_a_folder_named_projects_is_really_there`.)"""

    async def script(pc):
        assert await pc.ask("أنشئ مجلد باسم Projects على سطح المكتب") == ['open "Desktop new folder Projects"']
        assert pc.problems == []

    flow.play(monkeypatch, script)

    async def refused(pc):
        await pc.ask("أنشئ مجلد باسم Projects على سطح المكتب")
        assert pc.problems, "a folder that was not made is never said to be made"
        assert not any("تم" == said.strip(" .") for said in pc.said)

    flow.play(monkeypatch, refused, {'open "Desktop new folder Projects"': "folder_exists: Projects"})


def test_03_the_volume_changes_at_once_while_a_folder_opens(monkeypatch):
    """ارفع الصوت أثناء فتح مجلد: the level line is handed to the app while
    the folder's own command is still unanswered."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("خلي الصوت 80")
        await pc.answer('window volume "80"')
        assert pc.s.turn_busy() and not pc.s.waiting  # the folder is still opening; nothing queued
        await pc.answer('open "Downloads"')
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'window volume "80"'] and not pc.problems

    queue.play(monkeypatch, script)


def test_04_three_requests_in_a_row_run_in_order(monkeypatch):
    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("افتح الآلة الحاسبة")
        await pc.waiting(2)
        assert pc.lines == ['open "Downloads"']
        for line in ('open "Downloads"', 'open "Word"', 'open "Calculator"'):
            await pc.answer(line)
        await pc.waiting(0)
        await pc.quiet()
        assert pc.lines == ['open "Downloads"', 'open "Word"', 'open "Calculator"']

    queue.play(monkeypatch, script)


NINE = ("التنزيلات", "الوورد", "الآلة الحاسبة", "الرسام", "المفكرة", "الإعدادات", "الإكسل", "المستندات", "الصور")


def test_05_the_ninth_request_is_refused(monkeypatch):
    """Eight in hand (one running, seven waiting); the ninth is refused and
    said so, and the eight still run."""

    async def script(pc):
        assert MAX_WAITING == 7
        await pc.say(f"افتح {NINE[0]}")
        await pc.command('open "Downloads"')
        for name in NINE[1:8]:
            await pc.say(f"افتح {name}")
        await pc.waiting(7)
        assert not pc.problems
        await pc.say(f"افتح {NINE[8]}")
        await pc.pump(lambda: bool(pc.problems))
        assert len(pc.s.waiting) == 7 and "افتح الصور" not in [w.text for w in pc.s.waiting]
        assert pc.lines == ['open "Downloads"']

    queue.play(monkeypatch, script)


def test_06_stop_while_it_works_stops_it(monkeypatch):
    """قل وقف أثناء التنفيذ: the job ends, what waits is dropped, the app is
    told to stop and nothing new starts before it confirms. (The app's half,
    a long text cut where it is: session_fake
    `a_stop_cuts_a_long_text_while_it_is_typed`.)"""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        running = await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await pc.say("وقف")
        await pc.pump(lambda: bool(pc.stops))
        await pc.waiting(0)
        assert not pc.s.waiting
        await send(pc.ws, "computer.stopped", stop_id=pc.stops[-1], cmd_ids=[running["cmd_id"]], released=[])
        await pc.fresh()
        await pc.quiet()
        assert pc.lines == ['open "Downloads"'] and not pc.s.turn_busy()

    queue.play(monkeypatch, script, capabilities=("queue", "stop"))


def test_07_an_old_command_after_the_cancel_is_refused(monkeypatch):
    """The late answer of a stopped command moves nothing on, and the brain
    hands over nothing until the stop is confirmed. (The app's half, a
    command already on the wire is dropped unrun: session_fake
    `a_stop_that_arrives_behind_a_batch_comes_before_the_batchs_next_command`.)"""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        old = await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        await send(pc.ws, "computer.input.nack", scope="escape")
        await pc.pump(lambda: bool(pc.stops))
        await ack(pc.ws, old, ok=True)  # the old command answers "done" after the cancel
        await pc.fresh()
        await pc.quiet()
        assert pc.lines == ['open "Downloads"'], pc.lines  # Word, queued behind it, never ran
        assert not any(e for e in pc.ended if "الوورد" in e)

    queue.play(monkeypatch, script, capabilities=("queue", "stop"))


def test_08_deleting_asks_first(monkeypatch):
    """اطلب حذف ملف: a question first, and a "no" means nothing is deleted."""
    from brain_host import as_brain_host
    from test_elements import payload
    from test_live_098 import FIELD, SECRET, SEND

    from windolive.commands import parse_line
    from windolive.decide.local import LocalDecider
    from windolive.elements import parse_table
    from windolive.safety.gate import SafetyGate

    as_brain_host(monkeypatch, "windows")
    table = parse_table(payload(FIELD, SEND, SECRET))
    gate = SafetyGate(LocalDecider(), platform="windows", ask_unknown_focus=False)
    for line in ("press delete", "press shift+delete", "window empty_bin"):
        cmd = parse_line(line, width=1000, height=1000, elements=table)
        assert asyncio.run(gate.assess(cmd, None, "Task: احذف الملف")).action == "confirm", line

    async def script(pc):
        pc.approve = False
        assert await pc.ask("فرغ سلة المحذوفات") == []  # asked, answered no: the line never reached the app
        assert len(pc.confirms) == 1

    flow.play(monkeypatch, script)


def test_09_a_second_job_on_the_mouse_waits(monkeypatch):
    """Two jobs that both need the desktop: the second sends nothing until
    the first has ended."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("صغر كل النوافذ")
        await pc.waiting(1)
        await pc.quiet(0.4)
        assert pc.lines == ['open "Downloads"']  # one holder of the desktop
        await pc.answer('open "Downloads"')
        await pc.pump(lambda: len(pc.lines) == 2)
        assert pc.lines[1] != 'open "Downloads"'

    queue.play(monkeypatch, script)


def test_10_a_lost_connection_is_never_called_success(monkeypatch):
    """افصل الاتصال: the command was never answered, so the job is not
    "done" and nothing says it worked."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.waiting(1)
        s = pc.s
        task = s.current
        assert task is not None
        await pc.ws.close()
        async with asyncio.timeout(5):
            while s.job is not None and not s.job.done():
                await asyncio.sleep(0.02)
        await asyncio.sleep(0.1)
        # It is marked stopped, which the app shows as "did not finish".
        assert task in s.stopped, (task, s.stopped)
        assert not s.waiting and not pc.said, (s.waiting, pc.said)

    queue.play(monkeypatch, script)


def test_11_nothing_old_runs_after_a_restart(monkeypatch):
    """أعد التشغيل بعد التعطل: what waited, and what was timed for later,
    lived only in the session that died. A new one starts empty."""

    async def script(pc):
        await pc.say("افتح التنزيلات")
        await pc.command('open "Downloads"')
        await pc.say("افتح الوورد")
        await pc.say("شغل البلوتوث وبعد دقيقتين قفله")
        await pc.waiting(2)
        old = pc.s
        await pc.ws.close()  # the app died mid-job
        async with asyncio.timeout(5):
            while old.job is not None and not old.job.done():
                await asyncio.sleep(0.02)
        await asyncio.sleep(0.1)
        assert not old.waiting and old.later_count() == 0

    queue.play(monkeypatch, script)

    async def again(pc):
        await pc.quiet(0.6)
        assert pc.lines == [] and not pc.s.waiting and pc.s.later_count() == 0

    queue.play(monkeypatch, again)
