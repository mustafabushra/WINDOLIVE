"""The command accuracy set: everyday Windows commands as people say them, and
the exact lines each one must run. `python tests/command_accuracy.py` prints
the score of this version, per dialect; tests/test_command_accuracy.py fails
when a command runs the WRONG lines, or when the score drops.

Three results for one command:
  right    the lines below, with no model
  planner  not recognized: the model that looks at the screen takes it (slower, never wrong here)
  wrong    other lines: never allowed

Dialects: sa (Saudi, Gulf), eg (Egyptian), lv (Levantine), ms (MSA), en.
Add what a real user said and Windolive missed; never delete a phrase to
raise the score.
"""

from __future__ import annotations

DL = 'open "Downloads"'
W = "wait 400"  # after a window opened
N = "wait 60"
CHROME = 'open "Chrome profile ?"'
UP, DOWN = ("press volumeup",) * 5, ("press volumedown",) * 5


def win(action, name=""):
    return (f'window {action} "{name}"',) if name else (f"window {action}",)


# lines -> {dialect: phrases}
EXPECTED: list[tuple[tuple[str, ...], dict[str, list[str]]]] = [
    # ------------------------------------------------- the desktop and Start
    (win("desktop"), {
        "sa": ["امشي على سطح المكتب", "ودني سطح المكتب", "ابغى اشوف سطح المكتب", "روح سطح المكتب", "رجعني لسطح المكتب",
               "نزل كل البرامج", "خلني اشوف سطح المكتب", "اطلع لسطح المكتب"],
        "eg": ["وريني سطح المكتب", "روح على سطح المكتب", "عايز اشوف سطح المكتب", "صغر كل الشبابيك"],
        "lv": ["فرجيني سطح المكتب", "بدي شوف سطح المكتب", "روح ع سطح المكتب", "خدني عالديسكتوب"],
        "ms": ["اذهب إلى سطح المكتب", "انتقل إلى سطح المكتب", "أظهر سطح المكتب", "صغّر كل النوافذ"],
        "en": ["go to the desktop", "show desktop", "minimize everything", "take me to my desktop"],
    }),
    (("press cmd",), {
        "sa": ["افتح ابدأ", "افتح قائمة ابدأ", "اضغط على ابدأ", "افتح ستارت"],
        "eg": ["افتح قايمة ابدأ", "افتح الستارت"],
        "lv": ["افتح قائمة ابدا", "افتحلي ابدأ"],
        "ms": ["افتح قائمة ابدأ من فضلك", "اضغط زر ابدأ"],
        "en": ["open start", "open the start menu", "start menu"],
    }),
    # ------------------------------------------------- folders
    ((DL,), {
        "sa": ["افتح التنزيلات", "افتح مجلد التنزيلات", "ودني للتنزيلات", "وريني التنزيلات", "افتح لي التنزيلات",
               "ابغى التنزيلات"],
        "eg": ["افتحلي التنزيلات", "وريني التحميلات", "عايز افتح التحميلات"],
        "lv": ["افتحلي التنزيلات لو سمحت", "بدي افتح التحميلات", "فرجيني التنزيلات"],
        "ms": ["افتح التحميلات", "اعرض التنزيلات", "اذهب إلى التنزيلات"],
        "en": ["open downloads", "open my downloads", "go to downloads", "show me my downloads", "open the downloads folder"],
    }),
    (('open "Documents"',), {
        "sa": ["افتح المستندات", "ودني للمستندات"], "eg": ["افتحلي المستندات"], "lv": ["بدي المستندات"],
        "ms": ["افتح مجلد المستندات"], "en": ["open documents", "open my documents"],
    }),
    (('open "Pictures"',), {
        "sa": ["افتح مجلد الصور"], "eg": ["افتح فولدر الصور"], "lv": ["افتحلي مجلد الصور"],
        "ms": ["اعرض مجلد الصور"], "en": ["open the pictures folder", "open my pictures"],
    }),
    (('open "Recycle Bin"',), {
        "sa": ["افتح سلة المحذوفات", "افتح المحذوفات"], "eg": ["افتح سلة المهملات"], "lv": ["افتحلي سلة المحذوفات"],
        "ms": ["افتح سلة المهملات من فضلك"], "en": ["open the recycle bin"],
    }),
    # ------------------------------------------------- windows by name
    (win("minimize", "Downloads"), {
        "sa": ["صغر شاشة التنزيلات", "صغر التنزيلات", "نزل نافذة التنزيلات", "اخفي التنزيلات"],
        "eg": ["صغر شباك التحميلات", "صغرلي التنزيلات"], "lv": ["صغّر نافذة التنزيلات"],
        "ms": ["صغّر مجلد التنزيلات"], "en": ["minimize downloads", "minimize the downloads window", "hide the downloads folder"],
    }),
    (win("minimize", "Chrome"), {
        "sa": ["صغر كروم", "صغر شاشة كروم", "نزل كروم تحت"], "eg": ["صغر جوجل كروم"], "lv": ["صغرلي الكروم"],
        "ms": ["صغّر نافذة كروم"], "en": ["minimize chrome", "hide chrome"],
    }),
    (win("maximize", "Word"), {
        "sa": ["كبر الوورد", "كبر شاشة الوورد", "وسع الوورد"], "eg": ["كبر برنامج الوورد"], "lv": ["كبرلي الوورد"],
        "ms": ["كبّر نافذة وورد"], "en": ["maximize word", "maximize the word window"],
    }),
    (win("close", "Chrome"), {
        "sa": ["سكر كروم", "قفل كروم", "بند كروم", "اطلع من كروم"], "eg": ["اقفل كروم", "اقفل جوجل كروم"],
        "lv": ["سكر الكروم", "سكرلي كروم"], "ms": ["أغلق كروم", "اغلق نافذة كروم"], "en": ["close chrome", "quit google chrome"],
    }),
    (win("close", "Downloads"), {
        "sa": ["سكر التنزيلات", "قفل شاشة التنزيلات"], "eg": ["اقفل التحميلات"], "lv": ["سكر نافذة التنزيلات"],
        "ms": ["أغلق مجلد التنزيلات"], "en": ["close downloads", "close the downloads window"],
    }),
    (win("close", "Excel"), {
        "sa": ["سكر الاكسل", "سكر برنامج الاكسل"], "eg": ["اقفل الاكسيل"], "lv": ["سكّر الاكسل"], "ms": ["أغلق إكسل"],
        "en": ["close excel"],
    }),
    (win("right", "Chrome"), {
        "sa": ["حط كروم يمين", "ودي كروم على اليمين", "خلي كروم على اليمين"], "eg": ["حط كروم على اليمين"],
        "lv": ["حط الكروم عاليمين"], "ms": ["انقل كروم إلى اليمين"], "en": ["put chrome on the right", "move chrome to the right"],
    }),
    (win("left", "Word"), {
        "sa": ["حط الوورد يسار", "ودي الوورد على اليسار"], "eg": ["حط الوورد على الشمال"], "lv": ["حط الوورد عاليسار"],
        "ms": ["ضع وورد على اليسار"], "en": ["put word on the left", "snap word left"],
    }),
    (win("front", "Chrome"), {
        "sa": ["ارجع لكروم", "روح لكروم", "ودني على كروم"], "eg": ["ارجع على كروم"], "lv": ["ارجع عالكروم"],
        "ms": ["انتقل إلى كروم"], "en": ["switch to chrome", "go to chrome"],
    }),
    # ------------------------------------------------- the window in front
    (win("minimize"), {
        "sa": ["صغر الشاشة", "صغر النافذة", "نزل النافذة", "اخفي النافذة"], "eg": ["صغر الشباك"], "lv": ["صغر هالنافذة"],
        "ms": ["صغّر النافذة"], "en": ["minimize", "minimize this window", "minimize the window"],
    }),
    (win("maximize"), {
        "sa": ["كبر الشاشة", "كبر النافذة"], "eg": ["كبر الشباك"], "lv": ["كبر هالنافذة"], "ms": ["كبّر النافذة"],
        "en": ["maximize the window", "maximize"],
    }),
    (win("close"), {
        "sa": ["سكر النافذة", "سكر البرنامج", "بند النافذة"], "eg": ["اقفل الشباك", "اقفل البرنامج"], "lv": ["سكر هالنافذة"],
        "ms": ["أغلق النافذة", "أغلق هذه النافذة"], "en": ["close this window", "close the window"],
    }),
    (win("left"), {
        "sa": ["حط النافذة يسار"], "eg": ["حط الشباك على الشمال"], "lv": ["حط النافذة عاليسار"], "ms": ["ضع النافذة على اليسار"],
        "en": ["snap left"],
    }),
    (win("restore_all"), {
        "sa": ["رجع كل النوافذ", "رجع النوافذ"], "eg": ["رجع كل الشبابيك"], "lv": ["رجعلي كل النوافذ"], "ms": ["استعد كل النوافذ"],
        "en": ["restore all windows", "bring back all windows"],
    }),
    # ------------------------------------------------- sorting a folder
    ((DL, W, 'window sort_date "Downloads"'), {
        "sa": ["افتح التنزيلات ورتبها بالتاريخ", "رتب التنزيلات بالتاريخ", "رتب التنزيلات حسب التاريخ", "رتب ملفات التنزيلات بالاحدث"],
        "eg": ["رتب التحميلات بالتاريخ", "افتح التحميلات ورتبها بالتاريخ"], "lv": ["رتبلي التنزيلات حسب التاريخ"],
        "ms": ["رتّب التنزيلات حسب التاريخ"], "en": ["open downloads and sort by date", "sort downloads by date"],
    }),
    (win("sort_name"), {
        "sa": ["رتبها بالاسم", "رتب الملفات بالاسم"], "eg": ["رتب الملفات بالاسم"], "lv": ["رتبهم حسب الاسم"],
        "ms": ["رتّب الملفات حسب الاسم"], "en": ["sort by name", "sort the files by name"],
    }),
    (win("sort_size"), {
        "sa": ["رتب بالحجم"], "eg": ["رتبها بالحجم"], "lv": ["رتب الملفات حسب الحجم"], "ms": ["رتّب حسب الحجم"], "en": ["sort by size"],
    }),
    # ------------------------------------------------- browsers and profiles
    (('open "browser profile ?"',), {
        "sa": ["افتح المتصفح", "شغل المتصفح", "افتح النت", "ابغى المتصفح"], "eg": ["افتحلي المتصفح", "افتح البراوزر"],
        "lv": ["افتحلي النت"], "ms": ["افتح المتصفح من فضلك"], "en": ["open the browser", "open my browser"],
    }),
    ((CHROME,), {
        "sa": ["افتح كروم", "شغل كروم", "افتح قوقل كروم"], "eg": ["افتح جوجل كروم", "شغلي كروم"], "lv": ["افتحلي الكروم"],
        "ms": ["افتح متصفح كروم"], "en": ["open chrome", "launch google chrome", "open chrome please"],
    }),
    (('open "Chrome profile العمل"',), {
        "sa": ["افتح كروم بروفايل العمل", "افتح بروفايل العمل في كروم", "افتح كروم على بروفايل العمل"],
        "eg": ["افتح كروم ببروفايل العمل"], "lv": ["افتحلي كروم بروفايل العمل"], "ms": ["افتح كروم باستخدام بروفايل العمل"],
        "en": [],
    }),
    (('open "Chrome profile work"',), {"en": ["open chrome with the work profile", "open the work profile in chrome", "open chrome profile work"]}),
    # ------------------------------------------------- apps
    (('open "Claude Code"',), {
        "sa": ["افتح كلاود كود", "افتح كلاود كود اللي في الشريط", "افتح كلاود كود من شريط المهام", "شغل كلاود كود"],
        "eg": ["افتح كلود كود اللي في التاسك بار"], "lv": ["افتحلي كلاود كود اللي تحت"], "ms": ["افتح كلاود كود الموجود في شريط المهام"],
        "en": ["open claude code", "open claude code from the taskbar", "open claude code on the taskbar"],
    }),
    (('open "Claude"',), {"sa": ["افتح كلاود"], "eg": ["شغل كلاود"], "lv": ["افتحلي كلاود"], "ms": ["افتح برنامج كلاود"], "en": ["open claude"]}),
    (('open "WhatsApp"',), {
        "sa": ["افتح الواتس", "افتح الواتساب", "ابغى الواتس"], "eg": ["افتحلي الواتس اب", "شغل الواتس"], "lv": ["افتحلي الواتساب"],
        "ms": ["افتح واتساب"], "en": ["open whatsapp", "open whatsapp please"],
    }),
    (('open "Word"',), {"sa": ["افتح الوورد", "شغل الوورد"], "eg": ["افتح برنامج الوورد"], "lv": ["بدي الوورد"], "ms": ["افتح مايكروسوفت وورد"], "en": ["open word", "launch microsoft word"]}),
    (('open "Excel"',), {"sa": ["افتح الاكسل"], "eg": ["شغل الاكسيل"], "lv": ["افتحلي الاكسل"], "ms": ["افتح إكسل"], "en": ["open excel"]}),
    (('open "PowerPoint"',), {"sa": ["افتح البوربوينت"], "eg": ["افتح الباور بوينت"], "lv": ["افتحلي الباوربوينت"], "ms": ["افتح باوربوينت"], "en": ["open powerpoint"]}),
    (('open "Calculator"',), {"sa": ["افتح الحاسبة", "ابغى الحاسبة"], "eg": ["افتح الالة الحاسبة"], "lv": ["افتحلي الحاسبة"], "ms": ["افتح الآلة الحاسبة"], "en": ["open the calculator"]}),
    (('open "Notepad"',), {"sa": ["افتح المفكرة"], "eg": ["افتح النوت باد"], "lv": ["افتحلي المفكرة"], "ms": ["افتح المفكرة لو سمحت"], "en": ["open notepad"]}),
    (('open "Paint"',), {"sa": ["افتح الرسام"], "eg": ["افتح برنامج الرسم"], "lv": ["افتح الرسام"], "ms": ["افتح برنامج الرسام"], "en": ["open paint"]}),
    (('open "Camera"',), {"sa": ["افتح الكاميرا"], "eg": ["شغل الكاميرا"], "lv": ["افتحلي الكاميرا"], "ms": ["افتح الكاميرا"], "en": ["open the camera"]}),
    (('open "Spotify"',), {"sa": ["افتح سبوتيفاي"], "eg": ["شغل سبوتيفاي"], "lv": ["افتحلي سبوتيفاي"], "ms": ["افتح تطبيق سبوتيفاي"], "en": ["open spotify"]}),
    (('open "Visual Studio Code"',), {"sa": ["افتح في اس كود"], "eg": ["افتح فيجوال ستوديو كود"], "lv": [], "ms": [], "en": ["open vs code", "open visual studio code"]}),
    (("press cmd+e",), {"sa": ["افتح الملفات", "افتح ملفاتي"], "eg": ["افتح مستكشف الملفات"], "lv": ["افتحلي الملفات"], "ms": ["افتح مستكشف الملفات"], "en": ["open file explorer"]}),
    (("press control+shift+escape",), {"sa": ["افتح مدير المهام"], "eg": ["افتح التاسك مانجر"], "lv": ["افتحلي مدير المهام"], "ms": ["افتح مدير المهام من فضلك"], "en": ["open task manager"]}),
    # ------------------------------------------------- sites
    (('open "https://www.youtube.com"',), {"sa": ["افتح اليوتيوب", "ودني لليوتيوب"], "eg": ["افتحلي يوتيوب"], "lv": ["فتحلي اليوتيوب"], "ms": ["افتح يوتيوب"], "en": ["open youtube", "go to youtube"]}),
    (('open "https://mail.google.com"',), {"sa": ["افتح الجيميل", "افتح ايميلي"], "eg": ["افتح الايميل"], "lv": ["افتحلي الجيميل"], "ms": ["افتح البريد"], "en": ["open gmail"]}),
    (('open "https://www.youtube.com/results?search_query=%D9%82%D8%B7%D8%B7"',), {
        "sa": ["ابحث عن قطط في اليوتيوب", "افتح اليوتيوب وابحث عن قطط", "افتح يوتيوب وبعدين ابحث عن قطط"],
        "eg": ["دور على قطط في اليوتيوب"], "lv": ["دورلي ع قطط باليوتيوب"], "ms": ["ابحث في يوتيوب عن قطط"], "en": [],
    }),
    (('open "https://www.google.com/search?q=weather+today"',), {"en": ["google weather today", "search google for weather today", "search for weather today"]}),
    # ------------------------------------------------- settings
    (('open "Settings"',), {"sa": ["افتح الاعدادات", "افتح اعدادات الجهاز"], "eg": ["افتح الاعدادات"], "lv": ["افتحلي الاعدادات"], "ms": ["افتح إعدادات ويندوز"], "en": ["open settings"]}),
    (('open "wifi settings"',), {"sa": ["افتح الواي فاي", "افتح اعدادات الواي فاي"], "eg": ["افتح اعدادات الواي فاي"], "lv": ["افتحلي الواي فاي"], "ms": ["افتح إعدادات الواي فاي"], "en": ["open wifi settings"]}),
    (('window bluetooth_on',), {"sa": ["شغل البلوتوث", "شغلي البلوتوث"], "eg": ["شغللي البلوتوث"], "lv": ["شغل البلوتوث"], "en": ["turn on bluetooth", "turn bluetooth on"]}),
    (('window bluetooth_off',), {"sa": ["طفي البلوتوث", "سكر البلوتوث"], "eg": ["اقفل البلوتوث"], "lv": ["طفي البلوتوث"], "en": ["turn off bluetooth"]}),
    (('window desktop', 'window front "Chrome"'), {"sa": ["صغر كل النوافذ الا كروم"], "eg": ["صغرلي كل النوافذ ماعدا كروم"], "lv": ["صغر كل الشبابيك الا كروم"], "en": ["minimize everything except chrome"]}),
    (('open "bluetooth settings"',), {"sa": ["افتح البلوتوث"], "eg": ["افتح اعدادات البلوتوث"], "lv": ["افتحلي البلوتوث"], "ms": ["افتح إعدادات البلوتوث"], "en": ["open bluetooth settings"]}),
    (('open "taskbar settings"',), {"sa": ["افتح اعدادات شريط المهام"], "eg": [], "lv": [], "ms": ["افتح إعدادات شريط المهام"], "en": ["open taskbar settings"]}),
    # ------------------------------------------------- sound, screen, media
    (UP, {"sa": ["ارفع الصوت", "علي الصوت", "زيد الصوت"], "eg": ["علي الصوت شوية", "زود الصوت"], "lv": ["علّي الصوت"], "ms": ["ارفع الصوت"], "en": ["turn it up", "volume up", "turn up the volume"]}),
    (DOWN, {"sa": ["وطي الصوت", "نزل الصوت", "قصر الصوت"], "eg": ["وطي الصوت شوية"], "lv": ["وطّي الصوت"], "ms": ["اخفض الصوت"], "en": ["turn it down", "volume down"]}),
    (win("mute"), {"sa": ["اكتم الصوت", "سكت الصوت"], "eg": ["اقفل الصوت"], "lv": ["طفي الصوت"], "ms": ["اكتم الصوت"], "en": ["mute", "mute the sound"]}),
    (("press cmd+printscreen",), {"sa": ["خذ سكرين شوت", "صور الشاشة"], "eg": ["خد سكرين شوت", "اعمل سكرين شوت"], "lv": ["خود سكرين شوت"], "ms": ["التقط صورة للشاشة"], "en": ["take a screenshot"]}),
    (("press playpause",), {"sa": ["وقف الفيديو", "وقف المقطع", "كمل الفيديو"], "eg": ["وقف الاغنية"], "lv": ["وقف الفيديو"], "ms": ["أوقف الفيديو"], "en": ["pause the video", "pause the music"]}),
    (("press nexttrack",), {"sa": ["الاغنية اللي بعدها", "غير الاغنية"], "eg": ["الاغنية الجاية"], "lv": ["الاغنية التالية"], "ms": ["الأغنية التالية"], "en": ["next song", "skip this song"]}),
    # ------------------------------------------------- editing keys
    (("press control+c",), {"sa": ["انسخ", "انسخ هذا"], "eg": ["انسخه"], "lv": ["انسخها"], "ms": ["انسخ"], "en": ["copy this", "copy"]}),
    (("press control+v",), {"sa": ["الصق", "الصقه هنا"], "eg": ["الزق"], "lv": ["الصقها"], "ms": ["الصق هنا"], "en": ["paste", "paste it"]}),
    (("press control+z",), {"sa": ["تراجع", "الغ اخر شي"], "eg": ["تراجع"], "lv": ["تراجع"], "ms": ["تراجع"], "en": ["undo", "undo that"]}),
    (("press control+s",), {"sa": ["احفظ", "احفظ الملف"], "eg": ["احفظ"], "lv": ["احفظ"], "ms": ["احفظ الملف"], "en": ["save", "save the file"]}),
    (("press control+a",), {"sa": ["حدد الكل"], "eg": ["حدد الكل"], "lv": ["حدد الكل"], "ms": ["حدّد الكل"], "en": ["select all"]}),
    # ------------------------------------------------- several in one sentence
    ((DL, W, 'window minimize "Downloads"'), {"sa": ["افتح التنزيلات وصغرها", "افتح التنزيلات وبعدين صغرها"], "eg": ["افتح التحميلات وصغرها"], "lv": [], "ms": ["افتح التنزيلات ثم صغّرها"], "en": ["open downloads and minimize it"]}),
    ((CHROME, W, 'open "Word"'), {"sa": ["افتح كروم والوورد", "افتح كروم وافتح الوورد"], "eg": ["افتح كروم وبعدين الوورد"], "lv": ["افتحلي كروم والوورد"], "ms": ["افتح كروم ثم افتح وورد"], "en": ["open chrome and word", "open chrome and then open word"]}),
    (('window close "Chrome"', N, 'open "Word"'), {"sa": ["سكر كروم وافتح الوورد"], "eg": ["اقفل كروم وافتح الوورد"], "lv": ["سكر الكروم وافتح الوورد"], "ms": ["أغلق كروم ثم افتح وورد"], "en": ["close chrome and open word"]}),
    (('open "Word"', W, 'window maximize "Word"'), {"sa": ["افتح الوورد وكبره"], "eg": ["افتح الوورد وكبره"], "lv": [], "ms": ["افتح وورد وكبّره"], "en": ["open word and maximize it"]}),
    ((*UP, N, 'open "Spotify"'), {"sa": ["ارفع الصوت وافتح سبوتيفاي"], "eg": [], "lv": [], "ms": [], "en": ["turn up the volume and open spotify"]}),
]  # fmt: skip

# A second batch, written after the first and before the matcher was changed
# for it: 45 of 50 ran right the first time.
SECOND: list[tuple[tuple[str, ...], list[str]]] = [
    # the 0.9.9 live test
    (
        ('open "Edge profile ?"',),
        [
            "افتح متصفح مايكروسوفت",
            "افتح متصفح مايكروسوفت إيدج",
            "افتحي متصفح إيدج",
            "افتح متصفح ويندوز",
            "open microsoft browser",
        ],
    ),
    (
        ('open "Edge search الطقس في الرياض"',),
        [
            "افتحي في متصفح إيدج وابحثي عن الطقس في الرياض",
            "ابحثي عن الطقس في الرياض في متصفح إيدج",
            "افتحي ابحثي عن الطقس في الرياض في متصفح ايدج",
            "ابحث في إيدج عن الطقس في الرياض",
            "افتح إيدج وابحث عن الطقس في الرياض",
        ],
    ),
    (('open "Chrome search قطط وكلاب"',), ["ابحث في كروم عن قطط وكلاب"]),
    (
        ('open "Chrome search cheap flights"',),
        ["open chrome and search for cheap flights", "search for cheap flights in chrome"],
    ),
    (('window close "Edge"',), ["قفلي متصفح إيدج", "سكر متصفح مايكروسوفت"]),
    (
        ('window front "#2"',),
        ["اختاري ثاني نافذة", "اختار النافذة الثانية", "روح للنافذة الثانية", "choose the second window"],
    ),
    (('window front "#3"',), ["النافذة الثالثة", "افتح ثالث نافذة"]),
    (
        ("press alt+tab",),
        ["رجعني لنفس النافذة كنت فاتحها أنا", "ارجع للنافذة السابقة", "go back to the previous window"],
    ),
    (('window front "Claude Code"',), ["ارجع على نفس النافذة كنت فاتحها اللي هي كلاود كود", "ارجع لكلاود كود"]),
    (('open "WhatsApp"',), ["شغل لي الواتس"]),
    (('open "Downloads"',), ["ابغاك تفتح لي التنزيلات", "هات التنزيلات", "could you open the downloads folder please"]),
    (('window minimize "Chrome"',), ["ممكن تصغر لي كروم", "اخفي كروم"]),
    (('window close "Word"',), ["سكر لي الوورد لو سمحت", "بدي سكر الوورد"]),
    (("window desktop",), ["ابي ارجع لسطح المكتب", "طلع لي سطح المكتب"]),
    (('open "Videos"',), ["افتح مجلد الفيديوهات"]),
    (('open "sound settings"',), ["افتح اعدادات الصوت"]),
    (('window minimize "browser"',), ["صغر المتصفح"]),
    (('window maximize "browser"',), ["كبر المتصفح"]),
    (('window close "Calculator"',), ["سكر الحاسبة"]),
    (('window close "Notepad"',), ["اقفل النوت باد", "قم بإغلاق المفكرة"]),
    # the live test of 0.9.7 on the user's own PC
    (('open "Notepad"',), ["قم بفتح المفكرة", "افتح مفكرة النظام", "افتح المفكرة حق ويندوز"]),
    (('open "Notepad++"',), ["افتح نوت باد بلس بلس", "open notepad++"]),
    (
        (
            *DOWN,
            N,
            'open "https://www.youtube.com/results?search_query=%D9%85%D8%B4%D8%A7%D8%B1%D9%8A+%D8%A7%D9%84%D8%B9%D9%81%D8%A7%D8%B3%D9%8A"',
        ),
        ["وطي الصوت وبعدها افتح يوتيوب على فيديو مشاري العفاسي", "وطي الصوت وافتح يوتيوب على مشاري العفاسي"],
    ),
    (('open "Chrome profile ?"',), ["عايز افتح كروم", "open up chrome"]),
    (('open "Excel"',), ["ممكن تفتحلي الاكسل"]),
    (('open "Photoshop"',), ["افتح لي برنامج الفوتوشوب"]),
    (('open "Discord"',), ["شغل ديسكورد"]),
    (('window left "WhatsApp"',), ["حط الواتس على اليسار"]),
    (('window right "Word"',), ["خلي الوورد يمين", "move word to the right side"]),
    (('open "Documents"', "wait 400", 'window sort_name "Documents"'), ["رتب المستندات بالاسم"]),
    (('open "Documents"', "wait 400", 'window sort_size "Documents"'), ["افتح المستندات ورتبها بالحجم"]),
    (('open "Calculator"', "wait 400", 'window right "Calculator"'), ["افتح الحاسبة وحطها يمين"]),
    (('window close "Word"', "wait 60", 'window close "Excel"'), ["سكر الوورد والاكسل"]),
    (('window close "Spotify"',), ["close spotify"]),
    (('window minimize "Spotify"', "wait 60", 'open "Word"'), ["minimize spotify and open word"]),
    (('open "Edge profile ?"',), ["open edge"]),
    (('open "Calculator"',), ["bring up the calculator"]),
    (('window front "Chrome"',), ["go back to chrome", "رجع كروم"]),
    (('open "Downloads"', "wait 400", 'window sort_size "Downloads"'), ["sort my downloads by size"]),
    (('open "Chrome profile الشخصي"',), ["افتح كروم بروفايلي الشخصي"]),
    (('open "https://www.youtube.com"',), ["ادخل على اليوتيوب"]),
    (('open "https://x.com"',), ["افتح تويتر"]),
    (("press volumeup", "press volumeup", "press volumeup", "press volumeup", "press volumeup"), ["خلي الصوت اعلى"]),
    # Left to the model up to 0.9.18, which picked an old file by eye.
    (('window latest_file "Downloads/file"', 'open "<latest>"'), ["افتح آخر ملف في التنزيلات"]),
    (("press cmd+printscreen",), ["صور لي الشاشة", "لقطة شاشة", "ممكن سكرين شوت"]),
    (("window unmute",), ["كنسل الكتم"]),
    # the live test of 0.9.8: a level said as a number
    (
        win("volume", "50"),
        [
            "خلي الصوت 50",
            "خلي الصوت 50%",
            "خلي الصوت خمسين",
            "حط الصوت على ٥٠",
            "الصوت 50",
            "خلّي الصوت على خمسين بالمية",
            "خلي الصوت على النص",
            "ابغى الصوت 50",
            "عايز الصوت يبقى 50",
            "قم بضبط الصوت على 50",
            "اضبط مستوى الصوت على 50 لو سمحت",
            "ارفع الصوت إلى 50",
            "وطي الصوت لـ 50",
            "وطي الصوت لخمسين",
            "set volume to 50",
            "volume 50",
            "set the volume to fifty percent",
            "turn the volume down to 50",
        ],
    ),
    (win("volume", "75"), ["خلي الصوت خمسة وسبعين", "volume to seventy five"]),
    (win("volume", "100"), ["خلي الصوت على الاخر", "خلي الصوت كامل", "max volume"]),
    (win("volume", "0"), ["خلي الصوت صفر"]),
    (win("volume", "up 80"), ["ارفع الصوت 80", "علي الصوت 80"]),
    (win("volume", "down 20"), ["نزل الصوت 20", "وطي الصوت 20"]),
    (win("volume", "+10"), ["زود الصوت 10", "زيد الصوت عشرة بالمية", "increase the volume by 10"]),
    (win("volume", "-20"), ["نزل الصوت بنسبة 20", "نقص الصوت 20"]),
    # the live test of 0.9.8: files, the Recycle Bin (the gate asks, once), a recording
    (
        win("move_files", "Desktop"),
        [
            "ضع الملف على سطح المكتب",
            "حط الملف على سطح المكتب",
            "قص الملف وضعه على سطح المكتب",
            "قص الملف وحطه على المكتب",
            "انقله لسطح المكتب",
            "ودي هذا الملف على الديسكتوب",
            "move this file to the desktop",
            "cut the file and paste it on the desktop",
        ],
    ),
    (win("move_files", "Downloads"), ["انقل الملف للتنزيلات", "حط الملفات المحددة في التنزيلات"]),
    (win("copy_files", "Documents"), ["انسخ الملف إلى المستندات", "copy the selected files to documents"]),
    (
        win("hide_icons"),
        [
            "اخفي أيقونات سطح المكتب",
            "قم بإخفاء أيقونات سطح المكتب",
            "شيل الأيقونات اللي على سطح المكتب",
            "خفي الايقونات من الديسكتوب",
            "hide the desktop icons",
        ],
    ),
    (win("show_icons"), ["أظهر أيقونات سطح المكتب", "رجع أيقونات سطح المكتب", "وريني الايقونات", "show desktop icons"]),
    (
        win("save_as", "Desktop/خطة الشهر"),
        [
            "احفظ المستند على سطح المكتب باسم خطة الشهر",
            "احفظها في سطح المكتب باسم خطة الشهر",
            "حفظها على سطح المكتب باسم خطة الشهر",
            "احفظ الملف باسم خطة الشهر على سطح المكتب",
        ],
    ),
    (win("save_as", "Documents/Plan"), ["save the document as Plan in documents", "save it in my documents as Plan"]),
    (
        ('open "Microsoft Store search واتساب"',),
        [
            "ابحث عن واتساب في متجر مايكروسوفت",
            "شوف برنامج واتساب آخر إصدار له في متجر مايكروسوفت",
            "افتح متجر مايكروسوفت وابحث عن واتساب",
            "دور على تطبيق واتساب في المتجر",
        ],
    ),
    (('open "Microsoft Store search WhatsApp"',), ["find WhatsApp in the Microsoft Store"]),
    (win("record_start"), ["افتح تسجيل الشاشة فيديو", "افتح تسجيل الشاشة"]),
    (("window brighter",), ["علي الشاشة", "زيد الشاشة شوي"]),
    (
        ('window front "Chrome"', "wait 400", "press f5"),
        ["قم بتحديث صفحة كروم", "حدث صفحة كروم هذه", "refresh the chrome page"],
    ),
    (
        ("window empty_bin",),
        [
            "فضي سلة المحذوفات",
            "فرغ السلة",
            "قم بإفراغ سلة المهملات",
            "نظف سلة المحذوفات لو سمحت",
            "empty the recycle bin",
            "empty the trash",
        ],
    ),
    (
        ("window record_start",),
        ["سجل الشاشة", "الحين ممكن تسجل الشاشة فيديو؟", "ابدأ تسجيل الشاشة", "صور الشاشة فيديو", "record my screen"],
    ),
    # the live test of 0.9.9: the user's own folders and files, by name
    (
        ('open "Files/الرحلة"',),
        ["افتح مجلد الرحلة", "افتحي مجلد الرحلة", "افتحلي فولدر الرحلة", "open the folder الرحلة"],
    ),
    (
        ('window move_files "Files/الميزانية > Files/الرحلة"',),
        ["انقل ملف الميزانية إلى مجلد الرحلة", "انقلي ملف الميزانية لمجلد الرحلة", "حط ملف الميزانية في مجلد الرحلة"],
    ),
    (
        ('window move_files "Desktop/الميزانية > Files/الرحلة"',),
        ["انقل ملف الميزانية من سطح المكتب إلى مجلد الرحلة", "انقل ملف الميزانية من سطح المكتب لمجلد الرحلة"],
    ),
    (('window copy_files "Files/budget > Files/Work"',), ["copy the file budget to the folder Work"]),
    (
        ('open "last recording"',),
        ["افتح آخر تسجيل", "شغل آخر تسجيل", "شغل الفيديو اللي سجلته", "open the last recording"],
    ),
    (
        ("window record_start", "wait 10000", "window record_stop"),
        ["سجل الشاشة 10 ثواني ووقف التسجيل", "قومي بتسجيل الشاشة وبعد 10 ثواني وقفي التسجيل"],
    ),
    (
        ("window record_stop",),
        ["ممكن توقف التسجيل؟", "وقف التسجيل", "أوقف تسجيل الشاشة", "stop the recording", "stop recording"],
    ),
    (("window maximize",), ["كبر الشاشة حقتهم", "كبر النافذة حقته"]),
    (("window desktop",), ["أظهر سطح المكتب ثاني", "وريني سطح المكتب مرة ثانية"]),
    (win("brightness", "40"), ["خلي السطوع 40", "خلي سطوع الشاشة على 40", "set brightness to 40"]),
    ((*win("volume", "50"), N, 'open "https://www.youtube.com"'), ["خلي الصوت 50 وافتح يوتيوب"]),
    (  # the live test of 0.9.6 on the user's own PC
        ("press volumeup",) * 5
        + ("wait 60", "press cmd+printscreen", "wait 60", DL, "wait 400", 'window minimize "Downloads"'),
        ["ارفع الصوت، وخذ لقطة شاشة، وافتح التنزيلات ثم صغره", "ارفع الصوت,وخذ لقطة شاشة وافتح التنزيلات وصغرها"],
    ),
    (("press cmd+shift+s",), ["قص جزء من الشاشة", "snip part of the screen"]),
    (
        ('open "Downloads search السيرة الذاتية"',),
        ["ابحث عن السيرة الذاتية في التنزيلات", "دور على ملف السيرة الذاتية في التنزيلات"],
    ),
    (('open "Documents search tax"',), ["search in documents for tax", "find tax in my documents"]),
    (('open "Files search الفاتورة"',), ["ابحث في الجهاز عن الفاتورة", "ابحث عن الفاتورة في جهازي"]),
    (('open "Teams"',), ["افتح تيمز"]),
    (('window close "WhatsApp"',), ["قفّل الواتساب"]),
    (("press cmd+e",), ["ابغى افتح ملفاتي"]),
    (
        ("press volumedown", "press volumedown", "press volumedown", "press volumedown", "press volumedown"),
        ["نزلي الصوت"],
    ),
]

# Right after "افتح التنزيلات": what "it" is.
FOLLOW_UPS: list[tuple[tuple[str, ...], list[str]]] = [
    (win("minimize", "Downloads"), ["صغرها", "صغّرها لو سمحت", "نزلها", "اخفيها", "minimize it", "hide it"]),
    (win("maximize", "Downloads"), ["كبرها", "كبّرها", "maximize it"]),
    (win("close", "Downloads"), ["سكرها", "اقفلها", "قفلها", "بندها", "close it", "أغلقها"]),
    (win("front", "Downloads"), ["رجعها", "افتحها مرة ثانية", "افتحها"]),
    (win("sort_date", "Downloads"), ["رتبها بالتاريخ", "رتبها حسب التاريخ", "sort it by date"]),
    (win("right", "Downloads"), ["حطها يمين", "حطها على اليمين", "put it on the right"]),
    (win("left", "Downloads"), ["حطها يسار", "ودها يسار", "move it to the left"]),
]

# The model must take these: running any of them fast would be a guess.
PLANNER = [
    "افتح نافذة ثانية", "افتح كروم وابحث عن قطط ثم سكره", "لا تبحث في كروم عن قطط", "افتح كروم وابحث في يوتيوب عن قطط",
    "سكر النافذة الثانية", "قفلي الكمبيوتر",
    "خلي صوت كروم 50", "وطي صوت الفيديو 20", "خلي الصوت 150", "الصوت 50 دقيقة", "لا تخلي الصوت 50",
    "ارسل رسالة لأحمد في الواتس", "احذف الملف", "احذف كل شي في التنزيلات", "اطفي الجهاز",
    "أعد تشغيل الجهاز", "افتح الواتس وارسل لأمي السلام", "ادفع الفاتورة",
    "سكر الجهاز", "سكر الواي فاي", "افتح التنزيلات وارسل آخر ملف لأحمد", "كبر الصورة",
    "رتب الايميلات", "رتب سطح المكتب", "رتب الجدول بالتاريخ", "افتح سبوتيفاي وابحث عن فيروز",
    "افتح كروم وادخل على حسابي في البنك", "لا تسكر كروم", "ليش كروم بطيء", "سكر كل البرامج", "نزل برنامج زوم",
    "نزل كروم", "حمل الوورد", "سكر اليوتيوب", "كبر الصور", "delete this file", "send it", "open the last file",
    "close all windows", "انقل ملف التقرير لأحمد", "لا تفرغ السلة", "كيف أفرغ السلة؟", "سجل ملاحظة",
    "سجل صوتي", "أرسل التصوير لكلود", "انقل الموعد لبكرة", "احذف الملف وفرغ السلة", "download chrome", "turn off wifi", "don't close chrome",
    "when I open chrome close word", "sort my emails by date", "open chrome and log in to my bank",
    "سكر كروم بعد ساعة", "لو كروم مفتوح سكره", "هل كروم مفتوح؟", "افتح كروم أو الوورد", "بدل ما تفتح كروم افتح الوورد",
]  # fmt: skip


def score():
    """(rows, wrong, planned): rows is dialect -> [right, total]."""
    from windolive import fast

    rows: dict[str, list[int]] = {}
    wrong, planned = [], []
    downloads = fast.Target("Downloads", DL)

    def check(dialect, phrase, lines, last=None):
        p, why = fast.plan(phrase, platform="windows", last=last)
        got = p.lines if p else None
        row = rows.setdefault(dialect, [0, 0])
        row[1] += 1
        if got == tuple(lines):
            row[0] += 1
        elif got is None:
            planned.append((dialect, phrase, why))
        else:
            wrong.append((dialect, phrase, got, tuple(lines)))

    for lines, said in EXPECTED:
        for dialect, phrases in said.items():
            for phrase in phrases:
                check(dialect, phrase, lines)
    for lines, phrases in SECOND:
        for phrase in phrases:
            check("second batch", phrase, lines)
    for lines, phrases in FOLLOW_UPS:
        for phrase in phrases:
            check("follow-up", phrase, lines, downloads)
    row = rows.setdefault("left to the model", [0, 0])
    for phrase in PLANNER:
        row[1] += 1
        p, _ = fast.plan(phrase, platform="windows", last=downloads)
        t = None if p else fast.attempt(phrase, platform="windows")
        if p or t:
            wrong.append(("left to the model", phrase, (p or t).lines, ()))
        else:
            row[0] += 1
    return rows, wrong, planned


def report() -> str:
    rows, wrong, planned = score()
    right, total = (sum(r[i] for r in rows.values()) for i in (0, 1))
    out = [f"command accuracy: {right}/{total} = {100 * right / total:.1f}%  (wrong: {len(wrong)})"]
    out += [f"  {name}: {r}/{n}" for name, (r, n) in rows.items()]
    out += [f"  WRONG   {w}" for w in wrong]
    out += [f"  planner {p}" for p in planned]
    return "\n".join(out)


if __name__ == "__main__":
    print(report())
