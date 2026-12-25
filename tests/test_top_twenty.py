"""The twenty jobs people ask for most, each from the words to the command the
PC runs: through the server, the matcher, the safety gate and the wire, with a
scripted Windows client. Each must run the exact lines, ask nothing, need no
model, and start at once.

The phrases were written without looking at the catalogue's own. What a phrase
runs is never loosened here to make it pass."""

import statistics
import time

from test_fast_flow import play

DL = 'open "Downloads"'

TOP_TWENTY = {
    "show the desktop": (
        ["window desktop"],
        ["ودني على سطح المكتب", "وريني الديسكتوب", "بدي سطح المكتب", "go to desktop"],
    ),
    "open Start": (["press cmd"], ["افتح ابدأ", "افتحلي قائمة ابدأ", "open start menu"]),
    "open Downloads": ([DL], ["افتح التنزيلات", "افتحلي فولدر التحميلات", "بدي التنزيلات", "open the downloads"]),
    "minimize Downloads": (
        ['window minimize "Downloads"'],
        ["صغر شاشة التنزيلات", "نزل التنزيلات تحت", "minimize the downloads folder"],
    ),
    "open an app": (['open "Word"'], ["افتح الوورد", "شغل برنامج وورد", "افتحلي مايكروسوفت وورد", "open word please"]),
    "open an app pinned to the taskbar": (
        ['open "Claude Code"'],
        ["افتح كلاود كود اللي في الشريط", "افتح كلاود كود", "شغل كلاود كود من شريط المهام"],
    ),
    "open the browser": (
        ['open "browser profile ?"'],
        ["افتح المتصفح", "شغل المتصفح", "افتحلي المتصفح", "open the browser"],
    ),
    "open a site": (
        ['open "https://www.youtube.com"'],
        ["افتح يوتيوب", "ودني على اليوتيوب", "افتحلي اليوتيوب", "open youtube"],
    ),
    "search the web": (
        ['open "https://www.google.com/search?q=%D8%B7%D9%82%D8%B3+%D8%A7%D9%84%D8%B1%D9%8A%D8%A7%D8%B6"'],
        ["ابحث في قوقل عن طقس الرياض", "دور في جوجل على طقس الرياض"],
    ),
    "close an app": (['window close "Chrome"'], ["سكر كروم", "اقفل الكروم", "قفل لي كروم", "close chrome"]),
    "switch to an app": (['window front "Chrome"'], ["ارجع لكروم", "روح على كروم", "switch to chrome"]),
    "make the window big": (["window maximize"], ["كبر النافذة", "كبر الشباك", "maximize this window"]),
    "volume up": (["press volumeup"] * 5, ["ارفع الصوت", "علي الصوت", "زود الصوت", "volume up"]),
    "volume down": (["press volumedown"] * 5, ["وطي الصوت", "نزل الصوت", "قصر الصوت", "lower the volume"]),
    "mute": (["window mute"], ["اكتم الصوت", "اقطع الصوت", "mute"]),
    "take a screenshot": (["press cmd+printscreen"], ["خذ لقطة شاشة", "صور الشاشة", "take a screenshot"]),
    "open Settings": (
        ['open "Settings"'],
        ["افتح الاعدادات", "ودني للاعدادات", "افتح اعدادات الويندوز", "open settings"],
    ),
    "Wi-Fi settings": (['open "wifi settings"'], ["افتح اعدادات الواي فاي", "افتح الواي فاي", "open wifi settings"]),
    "copy": (["press control+c"], ["انسخ", "copy"]),
    "undo typing": (["press control+z"], ["تراجع", "undo"]),
}


def test_the_twenty_most_common_jobs_run_exactly_and_at_once(monkeypatch):
    wrong, took = [], []

    async def script(pc):
        for job, (lines, phrases) in TOP_TWENTY.items():
            for text in phrases:
                pc.s.fast_done = pc.s.fast_target = pc.s.fast_choice = None  # each on its own
                pc.later()
                confirms, problems, t0 = len(pc.confirms), len(pc.problems), time.perf_counter()
                try:
                    ran = await pc.ask(text)
                except TimeoutError:
                    ran = ["nothing: it waited for a model"]
                took.append(time.perf_counter() - t0 - 0.05)  # `ask` waits 50 ms itself
                ran = [" ".join(l.split()) for l in ran]
                if ran != lines or len(pc.confirms) > confirms or len(pc.problems) > problems:
                    wrong.append((job, text, ran, pc.problems[problems:]))

    play(monkeypatch, script)
    assert len(TOP_TWENTY) == 20
    print(f"\n{len(took)} requests, median {statistics.median(took) * 1000:.0f} ms, slowest {max(took) * 1000:.0f} ms")
    assert not wrong, "\n".join(map(str, wrong))
    assert statistics.median(took) < 1.0


def test_closing_asks_only_when_the_user_did_not_say_it(monkeypatch):
    async def script(pc):
        pc.approve = False
        assert await pc.ask("افتح ملف التقرير ولخصه") == []
        assert len(pc.confirms) == 1, "the planner's own idea"
        assert await pc.ask("سكر كروم") == ['window close "Chrome"']
        assert len(pc.confirms) == 1

    play(monkeypatch, script, planner='window close "Chrome"\n')


def test_a_day_of_follow_ups_and_several_jobs_at_once(monkeypatch):
    async def script(pc):
        assert await pc.ask("افتح التنزيلات") == [DL]
        assert await pc.ask("صغرها") == ['window minimize "Downloads"']
        assert await pc.ask("رجعها") == ['window front "Downloads"']
        assert await pc.ask("رتبها بالتاريخ") == ['window sort_date "Downloads"']
        assert await pc.ask("سكرها") == ['window close "Downloads"']
        assert await pc.ask("ارفع الصوت وخذ لقطة شاشة وافتح التنزيلات ثم صغره") == [
            *["press volumeup"] * 5,
            "press cmd+printscreen",
            DL,
            'window minimize "Downloads"',
        ]
        assert not pc.confirms and not pc.problems

    play(monkeypatch, script)
