"""The writing templates (src/windolive/writing.py): which one a request
needs, what it tells the model, and the check of a draft against the person's
own words. Names and addresses here are invented."""

import pytest

from windolive import writing as w

DINNER = "اكتب لي رسالة إلى صديقي محمد قول له العشاء الساعة 9 صباحا، لا الساعة 9 مساء في فندق أصيلة في جدة"


@pytest.mark.parametrize(
    "request_, kind",
    [
        (DINNER, w.MESSAGE),
        ("اكتب ايميل كامل للعميل عن المشروع", w.MESSAGE),
        ("ارسل لمحمد على الواتساب اني بتأخر", w.MESSAGE),
        ("write an email to Sam about the contract", w.MESSAGE),
        ("اكتب ايميل فيه ملخص الملف", w.MESSAGE),
        ("رد على آخر ايميل وقول له موافق", w.REPLY),
        ("اكتب رد على الرسالة المفتوحة", w.REPLY),
        ("reply to this email", w.REPLY),
        ("افتح الملف ولخصه", w.SUMMARY),
        ("سو لي تقرير عن مبيعات الشهر", w.REPORT),
        ("اكتب بحث عن القهوة", w.REPORT),
        ("ترجم هذا النص للانجليزي", w.TRANSLATE),
        ("اعد صياغة الفقرة", w.REWRITE),
        # Nothing is written here.
        ("افتح الايميل", ""),
        ("رد على المكالمة", ""),
        ("سوي بحث عن قطط", ""),
        ("ارسل الصورة في رسالة", ""),
        ("اكتب مرحبا", ""),
        ("افتح التنزيلات", ""),
        ("", ""),
    ],
)
def test_the_template_a_request_needs(request_, kind):
    assert w.kind_of(request_) == kind


def test_where_a_message_goes_is_only_what_was_named():
    assert w.where("اكتب رسالة لمحمد في الواتساب") == w.CHAT
    assert w.where("اكتب ايميل لسامي") == w.where("write to sami@example.com") == w.EMAIL
    assert w.where(DINNER) == ""


def test_every_template_has_its_job_and_never_sends():
    kinds = (w.MESSAGE, w.REPLY, w.SUMMARY, w.REPORT, w.TRANSLATE, w.REWRITE)
    guides = [w.guide(k) for k in kinds]
    assert len(set(guides)) == len(kinds)
    for text in guides:
        assert "Never send" in text and "Never make up" in text and "last word counts" in text
    assert w.guide("") == ""
    assert 'email "NAME" "SUBJECT" "BODY"' in w.guide(w.MESSAGE, w.EMAIL)
    assert 'email "NAME"' not in w.guide(w.MESSAGE, w.CHAT)
    assert "one paragraph" in w.guide(w.MESSAGE, w.CHAT)
    # A summary that goes out as an email has both.
    assert 'email "NAME"' in w.guide(w.SUMMARY, w.EMAIL) and "Read all of it" in w.guide(w.SUMMARY, w.EMAIL)


def test_notes_name_the_person_first_and_keep_addresses_here():
    notes = ["أحب القهوة", "أسلوبي مختصر", "محمد صديقي من الجامعة m@example.com"]
    text = w.about(DINNER, notes)
    assert text.index("محمد صديقي") < text.index("أحب القهوة")
    assert "@" not in text and "أسلوبي مختصر" in text
    assert w.about(DINNER, []) == ""
    many = w.about("اكتب رسالة لمحمد", [f"ملاحظة طويلة {'س' * 180} {i}" for i in range(39)] + ["محمد مديري"])
    assert "محمد مديري" in many and len(many) < w.MAX_ABOUT_CHARS + 400


@pytest.mark.parametrize(
    "said, draft",
    [
        (DINNER, "عزيزي محمد،\n\nالعشاء الساعة 9 مساءً في فندق أصيلة في جدة.\n\nتحياتي"),
        (DINNER, "العشاء الساعة التاسعة مساءً"),
        (DINNER, "العشاء الساعة 21:00"),
        (DINNER, "Dinner is at 9 p.m."),
        ("الساعة تسعة ونص الصبح", "الساعة 9:30 صباحاً"),
        ("الساعة 12 ونص الظهر", "الساعة الثانية عشرة والنصف ظهراً"),
        ("الساعة 8 الا ربع مساء", "الساعة 7:45 مساءً"),
        ("اجتماع بكرة الصبح الساعة 9", "غداً الساعة 9 صباحاً"),
        ("الموعد اليوم 6 ونص", "الموعد 6:30"),
        ("الدوام من 9 صباحا الى 9 مساء", "الدوام من 9 صباحاً إلى 9 مساءً"),
        ("الدوام من 9 الى 11 الصبح", "من 9 صباحاً إلى 11 صباحاً"),
        ("المبلغ ألف وخمسمية ريال", "المبلغ 1,500 ريال"),
        ("المبلغ 5 الاف", "المبلغ 5000"),
        ("ثلاثة وعشرين شخص", "23 شخصاً"),
        ("رقمي 0551234567", "رقمي 055 123 4567"),
        ("يوم الخميس 15/1", "Thursday, 15 January"),
        ("قل له شكرا", "1. أولاً\n2. ثانياً\nمساء الخير، وأتمنى أن يراجعها أحد الزملاء"),
        ("tell him yes", "You may come in, one of us is here."),
        ("راسلني على a@example.com", "بريدي a@example.com"),
    ],
)
def test_what_the_person_said_passes(said, draft):
    assert w.check(said, draft) == []


@pytest.mark.parametrize(
    "said, draft, kind, written",
    [
        (DINNER, "العشاء الساعة 9 صباحاً", w.TIME, "الساعة 9 صباحاً"),
        (DINNER, "العشاء الساعة التاسعة صباحاً", w.TIME, "الساعة التاسعة صباحاً"),
        (DINNER, "العشاء الساعة 10 مساءً", w.TIME, "الساعة 10 مساءً"),
        ("الاجتماع الساعة 7", "الاجتماع الساعة 7 مساءً", w.TIME, "الساعة 7 مساءً"),
        ("نتقابل بكرة", "نتقابل يوم الجمعة", w.DATE, "الجمعة"),
        ("نتقابل بكرة", "نتقابل 26 ديسمبر", w.DATE, "ديسمبر"),
        ("المبلغ 1500", "المبلغ 1600", w.NUMBER, "1600"),
        ("قل له تعال", "أحتاج خمسة أشخاص", w.NUMBER, "5"),
        ("ايميله a@example.com", "راسل b@example.com", w.WHO, "b@example.com"),
    ],
)
def test_what_nobody_said_is_named(said, draft, kind, written):
    assert (kind, written) in [(x.kind, x.written) for x in w.check(said, draft)]


def test_the_last_word_is_named_in_the_correction_and_for_the_person():
    wrong = w.check(DINNER, "العشاء الساعة 9 صباحاً")
    assert wrong[0].said == "الساعة 9 مساء"
    assert "الساعة 9 مساء" in w.again(wrong)
    assert w.look(wrong, True).startswith("راجع الوقت «الساعة 9 صباحاً»")
    assert w.look([], True) == ""


def test_numbers_of_a_page_that_was_read_may_be_used():
    assert w.check("اكتب له السعر اللي في الصفحة", "السعر 450", read={"450"}) == []
    assert w.check("اكتب له السعر اللي في الصفحة", "السعر 460", read={"450"})


@pytest.mark.parametrize(
    "request_, draft, wrong",
    [
        # The answer to "morning or evening?" stands apart from its hour.
        ("اكتب ايميل لمحمد العشاء الساعة 9 في جدة مساء", "العشاء الساعة 9 مساءً في جدة", 0),
        ("اكتب ايميل لمحمد العشاء الساعة 9 في جدة مساء", "العشاء الساعة 9 صباحاً في جدة", 1),
        ("العشاء الساعة 9 في جدة", "العشاء الساعة 9 مساءً في جدة", 1),
        # An hour in words, without "الساعة".
        ("العشاء تسعة ونص مساء", "العشاء الساعة 9:30 مساءً", 0),
        ("العشاء تسعة ونص مساء", "العشاء الساعة 9 مساءً", 1),
        ("نتقابل ثمانية صباحا", "نتقابل الساعة الثامنة صباحاً", 0),
    ],
)
def test_the_half_of_the_day_and_hours_in_words(request_, draft, wrong):
    assert len(w.check(request_, draft)) == wrong
