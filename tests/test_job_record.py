"""One record per request, owned by the code (server/job.py): what was asked,
every line tried and what the PC answered, and how it ended. Both ways of
doing a request write the same record."""

from test_fast_flow import play

from windolive.commands import parse_line
from windolive.server.job import DENIED, FAILED, OK, REFUSED, Job, Jobs


def last(pc):
    """The record of the request that ended last."""
    return list(pc.s.jobs._by_id.values())[-1]


def lines(job, state=None):
    return [s.cmd.raw for s in job.steps if state in (None, s.state)]


def test_a_direct_command_leaves_its_words_its_line_and_its_end(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        job = last(pc)
        assert job.said == "افتح التنزيلات"
        assert [(s.cmd.raw, s.state) for s in job.steps] == [('open "Downloads"', OK)]
        assert job.steps[0].proof == "seen"  # the client itself saw the window come
        assert job.outcome == "done"

    play(monkeypatch, script)


def test_each_request_has_a_record_of_its_own(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        await pc.ask("صغّرها")
        first, second = list(pc.s.jobs._by_id.values())[-2:]
        assert first.id != second.id
        assert lines(first) == ['open "Downloads"']
        assert lines(second) == ['window minimize "Downloads"']
        assert second.done_on("minimize") == ["Downloads"]

    play(monkeypatch, script)


def test_a_line_the_pc_turned_down_is_in_the_record_with_its_reason(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات")
        job = last(pc)
        assert lines(job, FAILED) == ['open "Downloads"']
        assert job.steps[0].why == "open_not_found"
        assert not job.worked()
        assert job.outcome != "done"

    play(monkeypatch, script, errors={'open "Downloads"': "open_not_found"})


def test_a_model_job_writes_the_same_record(monkeypatch):
    """The planner's lines, the one the PC refused and the one that then
    worked are all in the request's one record, in order."""

    async def script(pc):
        await pc.ask("جهز لي تقرير المبيعات في برنامج الجداول", wait=20)
        job = last(pc)
        assert job.said == "جهز لي تقرير المبيعات في برنامج الجداول"
        assert [(s.cmd.raw, s.state) for s in job.steps if s.cmd.verb == "open"] == [
            ('open "Sheets"', FAILED),
            ('open "Excel"', OK),
        ]
        assert job.refusals()[0].why.startswith("open_not_found")
        assert job.outcome == "done"

    play(
        monkeypatch,
        script,
        errors={'open "Sheets"': "open_not_found"},
        planner=['open "Sheets"', 'open "Excel"\ndone "opened Excel"'],
        decider="local",
    )


def test_a_line_the_code_did_not_send_is_recorded_as_refused(monkeypatch):
    """Win+D is a switch: the code does not send it (dispatch._better_way).
    The record says so, and that nothing ran."""

    async def script(pc):
        await pc.ask("ورني اللي ورا كل هالنوافذ المفتوحة عندي", wait=20)
        job = last(pc)
        assert lines(job, REFUSED) == ["press cmd+d"]
        assert job.steps[0].why == "not what was asked"
        assert "press cmd+d" not in pc.lines

    play(monkeypatch, script, planner=["press cmd+d", 'window desktop\ndone "shown"'], decider="local")


def test_what_a_request_did_is_asked_of_the_record_not_of_text():
    job = Job(7, "احذف مجلد التقارير")
    job.add(parse_line('window delete_files "Desktop/التقارير"'), OK, proof="seen", by=1)
    job.add(parse_line('window close "Notes"'), DENIED, "the user said no", by=1)
    job.add(parse_line('window close "Mail"'), OK, by=2)
    assert job.done_on("delete_files") == ["Desktop/التقارير"]
    assert job.done_on("close") == ["Mail"]  # the denied one closed nothing
    assert [s.cmd.raw for s in job.worked(by=2)] == ['window close "Mail"']
    assert job.last_refusal().why == "the user said no"
    assert [s.cmd.raw for s in job.worked(since=2)] == ['window close "Mail"']


def test_a_session_keeps_the_newest_records_only():
    jobs = Jobs()
    for i in range(1, 40):
        jobs.of(i, f"request {i}")
    assert jobs.get(1) is None and jobs.get(39).said == "request 39"
    assert jobs.of(39) is jobs.get(39)  # asked for again: the same record
