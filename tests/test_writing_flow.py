"""A whole message from a short request, through the session: the question
about the app, the template, the check and the link. A scripted planner and a
scripted Windows client; names and addresses are invented."""

import json
from urllib.parse import parse_qs, unquote, urlsplit

import pytest

from test_fast_flow import play

from windolive.fast import mail
from windolive.live.memory import Memory
from windolive.open_links import link_error, opens_message

DINNER = "اكتب لي {} إلى صديقي محمد قول له العشاء الساعة 9 صباحا، لا الساعة 9 مساء في فندق أصيلة في جدة"
BODY = "السلام عليكم محمد،\\n\\nأدعوك إلى العشاء الساعة 9 مساءً في فندق أصيلة في جدة.\\n\\nتحياتي"
GOOD = f'email "محمد" "دعوة عشاء" "{BODY}"\n'
WRONG = GOOD.replace("9 مساءً", "9 صباحاً")
DONE = 'done "الرسالة جاهزة"\n'


def opened(line):
    q = parse_qs(urlsplit(line.removeprefix('open "').removesuffix('"')).query)
    return {k: q[k][0] for k in ("to", "su", "body") if k in q}


def prompt(built, at=-1):
    return json.dumps(
        [m.content if isinstance(m.content, str) else str(m.content) for m in built[at]], ensure_ascii=False
    )


def test_an_email_is_written_whole_and_its_address_stays_on_the_pc(monkeypatch, tmp_path):
    (tmp_path / "x").mkdir()

    async def script(pc):
        await pc.ask("ايميل محمد هو m.friend@example.com")
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert len(ran) == 1 and pc.confirms == []
        got = opened(ran[0])
        assert got["to"] == "m.friend@example.com" and got["su"] == "دعوة عشاء"
        assert got["body"] == BODY.replace("\\n", "\n")
        note = pc.s.tasks.all()[-1].note if hasattr(pc.s.tasks, "all") else ""
        assert "تم الإرسال" not in note

    built = play(monkeypatch, script, planner=[GOOD, DONE], decider="local", memory=True, data_dir=str(tmp_path / "x"))
    assert "You are the user's secretary" in prompt(built, 0)
    for i in range(len(built)):
        assert "m.friend@example.com" not in prompt(built, i)


def test_the_notes_about_the_person_go_with_a_typed_request(monkeypatch, tmp_path):
    Memory.in_data_dir(str(tmp_path)).remember("محمد صديقي من الجامعة وأسلوبي معه رسمي")

    async def script(pc):
        await pc.ask(DINNER.format("ايميل"), wait=20)

    built = play(monkeypatch, script, planner=[GOOD, DONE], decider="local", memory=True, data_dir=str(tmp_path))
    assert "محمد صديقي من الجامعة" in prompt(built, 0)
    built = play(monkeypatch, script, planner=[GOOD, DONE], decider="local", memory=False, data_dir=str(tmp_path))
    assert "محمد صديقي من الجامعة" not in prompt(built, 0)


def test_other_requests_get_no_template_notes_or_room(monkeypatch, tmp_path):
    Memory.in_data_dir(str(tmp_path)).remember("محمد صديقي من الجامعة")

    async def script(pc):
        await pc.ask("خلي الخط أكبر في الصفحة هذي لو سمحت", wait=20)

    built = play(monkeypatch, script, planner=[DONE], decider="local", memory=True, data_dir=str(tmp_path))
    assert "secretary" not in prompt(built, 0) and "الجامعة" not in prompt(built, 0)


def test_a_wrong_time_is_corrected_once_before_anything_opens(monkeypatch):
    async def script(pc):
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert len(ran) == 1 and "9 مساءً" in opened(ran[0])["body"]
        assert not any("راجع" in s for s in pc.said)

    built = play(monkeypatch, script, planner=[WRONG, GOOD, DONE], decider="local")
    assert "last word is" in prompt(built, 1)


def test_a_time_that_stays_wrong_opens_and_the_person_is_told(monkeypatch):
    async def script(pc):
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert len(ran) == 1
        assert any(s.startswith("راجع الوقت «الساعة 9 صباحاً»") for s in pc.said)

    play(monkeypatch, script, planner=[WRONG, WRONG, DONE], decider="local")


def test_whatsapp_or_email_is_asked_once(monkeypatch):
    async def script(pc):
        assert await pc.ask(DINNER.format("رسالة")) == []
        assert pc.said == ["واتساب ولا إيميل؟"]
        ran = await pc.ask("ايميل", wait=20)
        assert len(ran) == 1 and "to" not in opened(ran[0])
        assert pc.said.count("واتساب ولا إيميل؟") == 1
        assert any("ما عندي عنوان «محمد»" in s for s in pc.said)

    built = play(monkeypatch, script, planner=[GOOD, DONE], decider="local")
    assert "فندق أصيلة" in prompt(built, 0) and 'email \\\\\\"NAME' in json.dumps(prompt(built, 0))


@pytest.mark.parametrize("answer", ["واتساب", "على الواتساب", "الأول"])
def test_the_answer_whatsapp_goes_on_with_the_whole_request(monkeypatch, answer):
    async def script(pc):
        await pc.ask(DINNER.format("رسالة"))
        assert await pc.ask(answer, wait=20) == ['open "WhatsApp"']

    built = play(monkeypatch, script, planner=['open "WhatsApp"\n', DONE], decider="local")
    assert "فندق أصيلة" in prompt(built, 0) and "one paragraph without any line break" in prompt(built, 0)


def test_the_voice_models_link_for_the_answer_does_not_replace_the_message(monkeypatch):
    """The voice passes on "واتساب" as the fixed command "open WhatsApp"."""

    async def script(pc):
        await pc.ask(DINNER.format("رسالة"))
        assert pc.s.open_question.waits == "channel"
        await pc.s.ask("واتساب", linked=("whatsapp", True), heard=True)
        await pc.s.job
        assert pc.s.open_question is None

    built = play(monkeypatch, script, planner=['open "WhatsApp"\n', DONE], decider="local")
    assert "فندق أصيلة" in prompt(built, 0)


def test_an_opened_message_is_told_once_when_its_job_goes_on(monkeypatch):
    async def script(pc):
        await pc.ask(DINNER.format("ايميل"), wait=20)
        said = len(pc.said)
        b = built[-1]
        assert b.job.mail is not None and b.job.look == ""
        assert await pc.s.letter_opened(b, True) == "" and len(pc.said) == said

    from windolive.server.session import Session

    built, real = [], Session.brain

    def brain(self, *a, **k):
        built.append(real(self, *a, **k))
        return built[-1]

    monkeypatch.setattr(Session, "brain", brain)
    play(monkeypatch, script, planner=[GOOD, DONE], decider="local")


def test_no_answer_and_another_request(monkeypatch):
    async def script(pc):
        await pc.ask("اكتب رسالة لمحمد")
        assert await pc.ask("لا خلاص") == []
        assert pc.said[-1] == "تمام، ما كتبت شي."
        await pc.ask("اكتب رسالة لمحمد")
        assert await pc.ask("افتح التنزيلات") == ['open "Downloads"']
        assert await pc.ask("افتح الواتساب") == ['open "WhatsApp"']  # the question is over

    play(monkeypatch, script)


def test_nothing_is_asked_when_it_is_known_where_it_goes(monkeypatch, tmp_path):
    async def script(pc):
        await pc.ask("ايميل محمد هو m.friend@example.com")
        pc.said.clear()
        ran = await pc.ask("اكتب رسالة لمحمد نصها نتقابل بكرة")
        assert opened(ran[0]) == {"to": "m.friend@example.com", "body": "نتقابل بكرة"}
        ran = await pc.ask("اكتب رسالة إلى صديقي محمد نصها نتقابل بكرة ان شاء الله")
        assert opened(ran[0])["to"] == "m.friend@example.com"
        ran = await pc.ask("اكتب ايميل لسامي نصه مرحبا")
        assert opened(ran[0]) == {"body": "مرحبا"}
        assert not any("ولا إيميل" in s for s in pc.said)

    play(monkeypatch, script, memory=True, data_dir=str(tmp_path))


def test_the_address_of_a_person_nobody_named_is_never_filled_in(monkeypatch, tmp_path):
    async def script(pc):
        await pc.ask("ايميل سارة هو sara@example.com")
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert "to" not in opened(ran[0])

    play(
        monkeypatch,
        script,
        planner=[GOOD.replace('"محمد"', '"سارة"'), DONE],
        decider="local",
        memory=True,
        data_dir=str(tmp_path),
    )


def test_an_address_the_model_made_up_is_left_out(monkeypatch):
    async def script(pc):
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert "to" not in opened(ran[0])
        assert any("mohammed@example.com" in s for s in pc.said)

    play(monkeypatch, script, planner=[GOOD.replace('"محمد"', '"mohammed@example.com"'), DONE], decider="local")


def test_a_text_too_long_for_the_link_is_not_cut(monkeypatch):
    long = GOOD.replace("تحياتي", "نص طويل عن المشروع " * 80)

    async def script(pc):
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert len(ran) == 1 and "تحياتي" in opened(ran[0])["body"]

    built = play(monkeypatch, script, planner=[long, GOOD, DONE], decider="local")
    assert "too long for one line" in prompt(built, 1)


def test_the_same_message_is_not_opened_twice(monkeypatch):
    async def script(pc):
        assert len(await pc.ask(DINNER.format("ايميل"), wait=20)) == 1

    play(monkeypatch, script, planner=[GOOD, GOOD, DONE], decider="local")


def test_a_message_typed_into_a_chat_is_checked_too(monkeypatch):
    text = "السلام عليكم محمد، العشاء الساعة 9 {} في فندق أصيلة في جدة"

    async def script(pc):
        ran = await pc.ask(DINNER.format("رسالة واتساب"), wait=20)
        assert [l for l in ran if l.startswith("type")] == [f'type "{text.format("مساءً")}"']

    planner = [f'type "{text.format("صباحاً")}"\n', f'type "{text.format("مساءً")}"\n', DONE]
    play(monkeypatch, script, planner=planner, decider="local")


def test_an_email_line_outside_a_windows_plan_runs_nothing(monkeypatch):
    from windolive.commands import client_line, parse_line

    assert client_line(parse_line(GOOD.strip())).startswith("email ")  # never sent: the brain turns it down

    async def script(pc):
        from windolive.server.session import NoModel

        b = pc.s.brain(model=NoModel())
        await pc.ask("افتح التنزيلات")
        page, letter, why = b.email_page(parse_line(GOOD.strip()))
        assert page is None and letter is None and why

    play(monkeypatch, script)


def test_the_link_holds_paragraphs_and_long_arabic():
    body = "السلام عليكم ورحمة الله وبركاته\n\n" * 20
    page = mail.link("a@example.com", "عنوان", body)
    assert page and len(page.encode()) <= 2000 and link_error(page) is None
    assert unquote(page.partition("&body=")[2]) == body.strip()
    assert mail.link("", "", body * 3) is None
    assert 700 < mail.fits("", "", body * 3) < 1000
    # Only the text has line breaks, and nothing hidden gets in.
    page = mail.link("a@example.com", "x\nBcc: y", "a\u202eb\x00\tc\r\nd")
    assert "su=x%20Bcc%3A%20y" in page and page.endswith("body=ab%20c%0Ad")


@pytest.mark.parametrize("bad", ["https://example.org/%0Aheader", "mailto:a@example.org?body=a%0Ab"])
def test_a_line_break_in_any_other_link_is_refused(bad):
    assert link_error(bad)
    gmail = "https://mail.google.com/mail/?view=cm&fs=1"
    assert link_error(f"{gmail}&body=a%0Ab") is None
    for part in ("&su=a%0Ab", "&to=a%0Ab", "&body=a%0Db", "&body=a#body=%0A"):
        assert link_error(gmail + part)


def test_words_like_delete_or_pay_in_a_message_ask_nothing(monkeypatch):
    risky = GOOD.replace("تحياتي", "احذف الملف القديم وادفع الفاتورة وأرسل كلمة السر " * 12)

    async def script(pc):
        ran = await pc.ask(DINNER.format("ايميل"), wait=20)
        assert len(ran) == 1 and "ادفع" in opened(ran[0])["body"]
        assert pc.confirms == []

    play(monkeypatch, script, planner=[risky, DONE], decider="local")


@pytest.mark.parametrize("decider", ["risky", "broken"])
def test_only_a_plain_message_link_is_let_through_unjudged(monkeypatch, decider):
    import asyncio

    from brain_host import as_brain_host

    from windolive.commands import parse_line
    from windolive.safety.gate import SafetyGate

    class Judge:
        name = "judge"

        async def decide(self, questions, *, text, images=()):
            raise RuntimeError("no answer")

    as_brain_host(monkeypatch, "windows")

    def verdict(link):
        gate = SafetyGate(Judge() if decider == "broken" else None, platform="windows")
        return asyncio.run(gate.assess(parse_line(f'open "{link}"'), None, "")).action

    gmail = "https://mail.google.com/mail/?view=cm&fs=1"
    letter = f"{gmail}&to=a@example.com&su=x&body=delete%20it%0Aand%20pay"
    assert opens_message(letter) and verdict(letter) == "allow"
    assert verdict("https://example.org/delete%20account%20pay") == "confirm"
    for other in (
        "https://mail.google.com.example.org/mail/?view=cm&fs=1&body=x",
        "https://mail.google.com/mail/?view=cm&fs=1",
        f"{gmail}&bcc=b@example.com&body=x",
        f"{gmail}&body=x&body=y",
        f"{gmail}&body=x#delete",
        f"{gmail}&su=a%0Ab",
        "mailto:a@example.com?body=x",
    ):
        assert not opens_message(other), other
