"""0.9.13 on a real laptop, 23 Dec 2026: one test per finding."""

from __future__ import annotations

import json

import pytest
from test_live_0912 import play

from windolive.fast import mail, mine
from windolive.server.session import NOT_SENT_NOTE


@pytest.mark.parametrize(
    "said",
    [
        "أرسل رسالة إلى sami@example.com ونصها إنه في اجتماع بكرة الساعة 7 صباحاً",
        "اكتب جيميل جديد عنوانه تجربة ونص مرحبا",
        "write an email to sami@example.com subject Hello body See you soon",
    ],
)
def test_the_voice_is_told_that_a_new_message_was_opened_and_not_sent(monkeypatch, said):
    """The voice said "تم إرسال الرسالة" three times: the note only said done,
    and the person's own word was "send"."""

    async def script(pc):
        lines = await pc.ask(said)
        assert len(lines) == 1 and mail.COMPOSE in lines[0]
        task = pc.s.tasks.recent(1)[0]
        assert NOT_SENT_NOTE.strip() in str(pc.s.describe(task))
        assert task.id not in pc.s.plain_done, "never the two-word 'done' for a message"

    play(monkeypatch, script)


def test_an_ordinary_command_still_gets_the_short_done(monkeypatch):
    async def script(pc):
        await pc.ask("افتح المفكرة")
        task = pc.s.tasks.recent(1)[0]
        assert "sent" not in str(pc.s.describe(task)) and task.id in pc.s.plain_done

    play(monkeypatch, script)


# ------------------------------------------------------------- notepad, save


@pytest.mark.parametrize(
    ("said", "lines"),
    [
        (
            "احفظي المفكرة باسم سامي داخل مجلد التجربة المفتوح",
            ['window save_as "Files/التجربة/سامي"'],
        ),
        ("احفظ الملف باسم سامي جوا مجلد التجربة", ['window save_as "Files/التجربة/سامي"']),
        # Many people call a folder "ملف"; where a file is saved it can only be one.
        ("احفظ الملف باسم سامي في ملف التجربة", ['window save_as "Files/التجربة/سامي"']),
        (
            "افتحي مفكرة جديدة واكتبي عليها سامي الأحمد واحفظي ملف المفكرة باسم سامي جوا ملف التجربة",
            [
                'open "Notepad"',
                "press control+n",
                'type "سامي الأحمد"',
                'window save_as "Files/التجربة/سامي"',
            ],
        ),
        (
            "افتح المفكرة واكتب مرحبا واحفظ الملف باسم سامي في مجلد التجربة",
            ['open "Notepad"', "press control+n", 'type "مرحبا"', 'window save_as "Files/التجربة/سامي"'],
        ),
    ],
)
def test_a_note_is_written_and_saved_by_name_without_the_model(said, lines):
    """The model typed the folder into the name field, Windows said the path
    does not exist, and "saved" was said three times."""
    from windolive import fast

    plan, why = fast.plan(said, platform="windows", phrases=None, front_app=None, last=None)
    assert plan is not None, why
    assert [x for x in plan.lines if not x.startswith("wait ")] == lines


@pytest.mark.parametrize(
    "said",
    [
        "افتحي مفكرة جديدة واكتبي عليها سامي واحفظي ملف المفكرة جوا مجلد التجربة",  # no name: never made up
        "افتح المفكرة واكتب قصيدة عن البحر واحفظها باسم بحر في المستندات",  # the words have to be written first
        "افتح كروم واكتب مرحبا",  # where in Chrome? look first
        "احفظ الملف باسم سامي في ملف pdf",  # a kind of file, not a folder
    ],
)
def test_what_cannot_be_known_is_left_to_a_look_at_the_screen(said):
    from windolive import fast

    plan, _ = fast.plan(said, platform="windows", phrases=None, front_app=None, last=None)
    assert plan is None


def test_the_reason_a_save_failed_is_the_programs_own_words():
    from windolive.fast import speak

    error = "save_asks: the file is not there; the program says: المسار غير موجود. تحقق من المسار"
    assert "المسار غير موجود" in speak.why(error, "", True)
    assert "the program says" in speak.why(error, "", False)
    plain = "save_asks: the file is not there yet; the program may be asking something"
    assert speak.why(plain, "", True) == "الملف لسه ما ظهر هناك، شوف إذا البرنامج يسألك عن شي"


def test_a_press_that_changed_the_screen_does_not_prove_a_save(monkeypatch):
    """Save was pressed, the screen changed (to "the path does not exist"),
    and that change was taken as proof. Where a file is saved the model has
    to look at the result."""
    import test_fast_flow as flow
    import test_live_0910 as before
    from test_instant import frame, send
    from test_numbers import button, ready

    real_ack = flow.ack

    async def ack(ws, c, **kw):
        await real_ack(ws, c, **kw)
        if c["line"] == "press #1":
            await ws.send(frame(seq=40, color="red", ts=9.0))  # something came up
            await send(ws, "media.frame.meta", seq=40, display=7)

    monkeypatch.setattr(flow, "ack", ack)

    async def script(pc):
        ready(pc, button("Save", 10))
        await pc.ask("احفظي ملف المفكرة داخل مجلد التجربة مباشرة", wait=20)

    built = before.play(
        monkeypatch,
        script,
        planner=['press #1\ndone "تم حفظ الملف"\n', 'say "الملف ما انحفظ"\n', 'done "ok"\n'],
        decider="local",
    )
    assert len(built) >= 2 and "Find on it the thing that proves" in str(built[1])


# ------------------------------------------------- whom a message is for

TO = "https://mail.google.com/mail/?view=cm&fs=1&to=sami%40example.com"


def _query(line):
    from urllib.parse import parse_qs, urlsplit

    return parse_qs(urlsplit(line.split('"')[1]).query)


def test_an_address_that_was_only_heard_is_never_filled_in(monkeypatch):
    """The voice model made "the same address as last time" into an address
    nobody had said, misspelled, and it went into "To"."""

    async def script(pc):
        lines = await pc.ask("أرسل الإيميل إلى wrong@example.com", spoken=True)
        assert len(lines) == 1 and "to" not in _query(lines[0]) and "wrong" not in lines[0]
        assert "wrong@example.com" in pc.said[-1] and "سمعته" in pc.said[-1]
        note = str(pc.s.describe(pc.s.tasks.recent(1)[0]))
        assert "NO receiver" in note and "Never spell out or make up an email address" in note
        assert NOT_SENT_NOTE.strip() in note
        # The same address, typed by the person: it is theirs.
        lines = await pc.ask("أرسل الإيميل إلى wrong@example.com")
        assert _query(lines[0])["to"] == ["wrong@example.com"]
        # And once typed, saying it is enough for the rest of the session.
        lines = await pc.ask("أرسل الإيميل إلى wrong@example.com", spoken=True)
        assert _query(lines[0])["to"] == ["wrong@example.com"]

    play(monkeypatch, script)


def test_a_person_is_kept_once_typed_and_found_by_name(monkeypatch):
    async def script(pc):
        # Heard: not kept, and the person is told why.
        assert await pc.ask("ايميل سامي هو sami@example.com", spoken=True) == []
        assert "ما حفظت العنوان" in pc.said[-1] and pc.s.fast_mine().address_of("سامي") is None
        # Typed: kept.
        assert await pc.ask("ايميل سامي هو sami@example.com") == []
        assert "حفظت في ذاكرتي" in pc.said[-1] and pc.s.fast_mine().address_of("سامي") == "sami@example.com"
        said = len(pc.said)
        lines = await pc.ask("اكتب ايميل لسامي عنوانه تجربة ونصه مرحبا يا سامي", spoken=True)
        q = _query(lines[0])
        assert (q["to"], q["su"], q["body"]) == (["sami@example.com"], ["تجربة"], ["مرحبا يا سامي"])
        assert len(pc.said) == said, "nothing was left out, so nothing more is said"
        note = str(pc.s.describe(pc.s.tasks.recent(1)[0]))
        assert "addressed to sami@example.com (سامي)" in note
        # "The same address" is the one that was just filled in.
        lines = await pc.ask("ارسل ايميل الى نفس البريد اللي ارسلنا له المره الماضيه ونصه شكرا", spoken=True)
        assert _query(lines[0])["to"] == ["sami@example.com"]
        # Another name is never guessed from one that is close to it.
        lines = await pc.ask("اكتب ايميل لسام نصه مرحبا", spoken=True)
        assert "to" not in _query(lines[0]) and "ما عندي عنوان «سام»" in pc.said[-1]

    play(monkeypatch, script)


def test_the_same_address_with_none_before_opens_without_a_receiver(monkeypatch):
    async def script(pc):
        lines = await pc.ask("ارسل الايميل الى نفس البريد", spoken=True)
        assert lines == ['open "https://mail.google.com/mail/?view=cm&fs=1"']
        assert "ما عندي عنوان سابق" in pc.said[-1]

    play(monkeypatch, script)


def test_whom_it_is_for_completes_the_message_opened_a_moment_ago(monkeypatch):
    """Three compose tabs: the subject and the text, then one with only "To",
    then all of it again."""

    async def script(pc):
        await pc.ask("ايميل سامي هو sami@example.com")
        long = "السلام عليكم ورحمة الله وبركاته، " + "أبغى أتعلم معكم كيف أرسل رسائل من اللابتوب إلى الجوال. " * 5
        assert len(long) > 300, "a long text is still one direct command"
        lines = await pc.ask(f"اكتب إيميل عنوانه احضر الزبون معك، ونصه {long}", spoken=True)
        q = _query(lines[0])
        assert q["su"] == ["احضر الزبون معك"] and q["body"] == [long.strip()] and "to" not in q
        lines = await pc.ask("أرسل الإيميل لسامي", spoken=True)
        q = _query(lines[0])
        assert (q["to"], q["su"], q["body"]) == (["sami@example.com"], ["احضر الزبون معك"], [long.strip()])
        # It was used: a later message to him starts empty.
        lines = await pc.ask("اكتب ايميل لسامي", spoken=True)
        assert lines == [f'open "{TO}"']

    play(monkeypatch, script)


def test_a_person_is_not_a_word_with_a_meaning():
    """An address is only ever a receiver: "افتح مجلد سامي" stays as said."""
    from windolive.fast.mine import Mine, told

    m = Mine(None)
    assert m.add({"kind": "means", "say": "سامي", "mean": "sami@example.com"}) == ""
    assert m.entries()[0]["kind"] == "person"
    assert m.apply("افتح مجلد سامي") == ("افتح مجلد سامي", [])
    assert m.knows("SAMI@example.com") and not m.knows("sam@example.com")
    assert told("اكتب ايميل لسامي sami@example.com") is None, "a request to write is not a lesson"
    assert told("Sami's email is sami@example.com") == {"kind": "person", "say": "Sami", "mean": "sami@example.com"}


def test_the_model_cannot_fill_in_an_address_nobody_wrote(monkeypatch):
    """The planner's own line with a made-up receiver is refused; the same
    line with an address the person typed runs."""
    made_up = 'open "https://mail.google.com/mail/?view=cm&fs=1&to=wrong%40example.com&body=x"\ndone "فتحت الرسالة"'

    async def script(pc):
        lines = await pc.ask("جهز رد مناسب لخالد على رسالته الاخيره", wait=20, spoken=True)
        assert not any("wrong" in line for line in lines), lines

    play(monkeypatch, script, planner=made_up)

    async def typed(pc):
        lines = await pc.ask("جهز رد مناسب لخالد على رسالته الاخيره wrong@example.com", wait=20)
        assert any("wrong%40example.com" in line for line in lines), lines

    play(monkeypatch, typed, planner=made_up)


# ------------------------------------------------------- folders, by name


@pytest.mark.parametrize(
    ("said", "line"),
    [
        ("سوي مجلد فاضي باسم رحلة.", 'open "Desktop new folder رحلة"'),
        ("انشئ مجلد فارغ اسمه رحلة", 'open "Desktop new folder رحلة"'),
        ("create an empty folder called Trip", 'open "Desktop new folder Trip"'),
    ],
)
def test_an_empty_folder_is_a_new_folder(monkeypatch, said, line):
    """ "فاضي" sent it to the model: 12 s to the first step, 28 s in all, and
    the same line written twice."""

    async def script(pc):
        assert await pc.ask(said) == [line]

    play(monkeypatch, script)


def test_the_voice_is_told_that_it_was_deleted(monkeypatch):
    """ "جاري معالجة الطلب", and then nothing about whether it was gone."""
    from windolive.server.session import DELETED_NOTE

    async def script(pc):
        assert await pc.ask("احذف مجلد رحلة") == ['window delete_files "Files/رحلة"']
        task = pc.s.tasks.recent(1)[0]
        assert DELETED_NOTE.strip() in str(pc.s.describe(task)) and task.id not in pc.s.plain_done

    play(monkeypatch, script)


# ------------------------------------------------- "done" only with proof


def _last_note(pc):
    return pc.s.tasks.all()[-1].notes[-1] if hasattr(pc.s.tasks, "all") else ""


def test_text_that_came_out_wrong_is_never_reported_as_written(monkeypatch):
    """0.9.13 on his laptop: a garbled line in Notepad, and "كتبت"."""
    said = "افتح مفكرة جديدة واكتب مرحبا يا عالم"

    async def script(pc):
        typed = 'type "مرحبا يا عالم"'
        pc.observed[typed] = {"via": "hid-events", "typed": "differs"}
        assert typed in await pc.ask(said, wait=8)
        assert any("مو نفس اللي كتبته" in x for x in pc.said), pc.said
        assert not pc.s.plain_done
        pc.said.clear()
        pc.observed[typed] = {"via": "hid-events", "typed": "unread"}
        await pc.ask(said, wait=8)
        assert any("ما قدرت أتأكد" in x for x in pc.said), pc.said
        assert not pc.s.plain_done
        pc.said.clear()
        pc.observed[typed] = {"via": "hid-events", "typed": "seen"}
        await pc.ask(said, wait=8)
        assert not any("أتأكد" in x or "مو نفس" in x for x in pc.said), pc.said

    play(monkeypatch, script)


def test_copied_is_said_only_when_the_clipboard_took_something(monkeypatch):
    async def script(pc):
        pc.observed["press control+c"] = {"via": "hid-events", "copied": False}
        assert await pc.ask("انسخ") == ["press control+c"]
        assert pc.said == ["ما انتسخ شي: ما فيه شي محدد."]
        assert not pc.s.plain_done
        pc.said.clear()
        pc.observed["press control+c"] = {"via": "hid-events", "copied": True}
        await pc.ask("انسخ")
        assert pc.said == [] and len(pc.s.plain_done) == 1

    play(monkeypatch, script)


def test_keys_after_which_the_screen_stayed_the_same_are_not_done(monkeypatch):
    async def script(pc):
        assert await pc.ask("حدد الكل") == ["press control+a"]
        assert pc.said == ["سويت الخطوات، وما قدرت أتأكد من النتيجة."]
        assert not pc.s.plain_done
        # What the client itself checks needs no second look and no hedge.
        pc.said.clear()
        await pc.ask("صغر كروم")
        await pc.ask("علي الصوت")
        assert pc.said == [] and len(pc.s.plain_done) == 2

    play(monkeypatch, script)


def test_what_proves_a_line():
    from types import SimpleNamespace as R

    from windolive.brain.loop import DIFFERS, NOT_COPIED, SEEN, UNSEEN, proof

    from windolive.commands import parse_line

    def how(line, **res):
        return proof(parse_line(line), R(**res))

    assert how('type "x"', typed="seen") == SEEN
    assert how('type "x"', typed="differs") == DIFFERS
    assert how('type "x"', typed="unread") == UNSEEN
    assert how('type "x"') == UNSEEN  # an older client says nothing
    assert how("press control+c", copied=True) == SEEN
    assert how("press control+c", copied=False) == NOT_COPIED
    assert how("press control+v") == UNSEEN
    assert how("press volumeup") == SEEN
    assert how('open "Notepad"', opened_starting=True) == UNSEEN
    assert how('open "Notepad"') == SEEN
    assert how('window minimize "Chrome"') == SEEN


# ----------------------------------------- memory: answers to "which one?"


def test_the_same_answer_twice_is_not_asked_a_third_time(monkeypatch, tmp_path):
    """He asked for a memory that learns: until now only "دايما" kept a pick."""
    from test_fast_flow import PROFILES

    ask = 'open "browser profile ?"'

    async def script(pc):
        assert await pc.ask("افتح المتصفح") == [ask]
        assert await pc.ask("Work") == ['open "Google Chrome profile Work"']
        assert not any("حفظت" in x for x in pc.said)  # once is not a habit
        await pc.ask("افتح المتصفح")
        await pc.ask("الأول")
        assert "«Google Chrome» يعني «Work»" in pc.said[-1]
        # The third time: the question is not put, the learned one opens.
        pc.said.clear()
        assert await pc.ask("افتح المتصفح") == [ask, 'open "Google Chrome profile Work"']
        assert not any("أي بروفايل" in x for x in pc.said)
        assert pc.s.fast_choice is None

    play(monkeypatch, script, {ask: PROFILES}, data_dir=str(tmp_path), memory=True)
    kept = json.loads((tmp_path / "my-memory.json").read_text(encoding="utf-8"))["entries"]
    assert [(e["kind"], e["what"], e["say"], e["mean"]) for e in kept] == [("pick", "profile", "Google Chrome", "Work")]


def test_a_learned_answer_is_only_ever_one_of_the_real_choices(tmp_path):
    m = mine.Mine(tmp_path / "my-memory.json")
    assert not m.answered("app", "Notes", "Sticky Notes")
    assert not m.answered("app", "Notes", "Notepad")  # another answer: the count starts again
    assert m.answered("app", "Notes", "Notepad")
    assert m.pick_for("app", "notes")["mean"] == "Notepad"
    assert m.pick_for("profile", "notes") is None
    assert not m.answered("window", "Notes", "Notepad")  # windows are never learned
    assert m.apply("افتح notes")[0] == "افتح notes"  # it is no word with a meaning
    # He answers something else where it asked again: the old one goes.
    assert not m.answered("app", "Notes", "Sticky Notes")
    assert m.pick_for("app", "Notes") is None
    # Deleted on the page: learned again only from two new answers.
    m.answered("app", "Notes", "Sticky Notes")
    assert m.delete({"kind": "pick", "what": "app", "say": "Notes"}) == ""
    assert not m.answered("app", "Notes", "Sticky Notes")


def test_ask_me_every_time_forgets_the_learned_profile(monkeypatch, tmp_path):
    from test_fast_flow import PROFILES

    ask = 'open "browser profile ?"'

    async def script(pc):
        for _ in range(2):
            await pc.ask("افتح المتصفح")
            await pc.ask("Work")
        await pc.ask("اسألني عن البروفايل كل مرة")
        assert await pc.ask("افتح المتصفح") == [ask]
        assert pc.s.fast_choice is not None

    play(monkeypatch, script, {ask: PROFILES}, data_dir=str(tmp_path), memory=True)


# ------------------------------------------- memory: "لا، قصدي ..."


def test_what_was_meant_runs_at_once_and_is_kept_only_when_told_to(monkeypatch, tmp_path):
    async def script(pc):
        assert await pc.ask("افتح المستندات") == ['open "Documents"']
        assert await pc.ask("لا، قصدي افتح التنزيلات") == ['open "Downloads"']
        assert pc.said[-1] == "تبغاني أحفظ إن «افتح المستندات» يعني «افتح التنزيلات»؟ قل: احفظها."
        # Not kept yet: a "no" alone teaches nothing.
        assert pc.s.fast_phrases().items()["taught"] == []
        assert await pc.ask("احفظها") == []
        assert "تعلمت" in pc.said[-1]
        assert await pc.ask("افتح المستندات") == ['open "Downloads"']

    play(monkeypatch, script, data_dir=str(tmp_path), memory=True)


@pytest.mark.parametrize(
    ("said", "rest"),
    [
        ("لا، قصدي افتح التنزيلات", "افتح التنزيلات"),
        ("لا لا انا اقصد كروم", "كروم"),
        ("غلط، أقصد الوورد.", "الوورد"),
        ("no, I meant Downloads", "Downloads"),
        ("لا", None),
        ("قصدي التنزيلات", None),  # no "no": a sentence of its own
        ("لا تفتح التنزيلات", None),
    ],
)
def test_the_words_of_a_correction(said, rest):
    from windolive import fast

    assert fast.meant(said) == rest


# ----------------------------------------- a job that stopped half way


def test_a_command_that_stops_half_way_says_what_was_done_and_what_was_not(monkeypatch):
    async def script(pc):
        await pc.ask("افتح التنزيلات وبعدها سكر كروم وبعدها افتح الوورد")
        assert pc.problems == [
            "ما تم إغلاق «Chrome»: النافذة ما تغيّرت، يمكن تسألك عن شي مثل حفظ الملف. "
            "اللي قبلها تم: فتح «Downloads». والباقي ما سويته: فتح «Word»."
        ]

    play(monkeypatch, script, {'window close "Chrome"': "window_unchanged: x"})


def test_where_a_job_stopped_in_words():
    from windolive.fast import speak

    assert speak.so_far(['open "Downloads"'], (), True, rest_unknown=True) == (
        " اللي قبلها تم: فتح «Downloads». وقفت هنا، وباقي الطلب ما انسوى."
    )
    assert speak.so_far((), (), True, rest_unknown=True) == " ما تم شي قبلها. وقفت هنا، وباقي الطلب ما انسوى."
    assert speak.so_far((), (), True) == ""
    assert "Not done after it" in speak.so_far((), ['open "Word"'], False)
