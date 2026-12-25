# Architecture

How WINDOLIVE is built, from the outside in (the [C4](https://c4model.com) way), as of 0.9.20. [بالعربي](#المعمارية)

## The complete structure

![From your words to your screen, in one picture](full-structure-en.png)

## Level 1: the app and what is around it

![WINDOLIVE, the person, the models, GitHub, Windows and the browser](1-context-en.png)

## Level 2: the main parts

![The brain, the Windows app, the MCP server, the bridge, the browser extension and the files they keep](2-containers-en.png)

## Level 3: inside the brain

![The way of a request through the brain, from its first word to "done"](3-components-en.png)

## Level 4: the code, with an example

![A request to write an email, file by file](4-code-en.png)

## Where to look in the code

Python files are under `src/windolive/`, the others under `clients/`.

| What it does | Where |
|---|---|
| Keeps your speech until the connection is ready | `core/src/lane.rs` |
| Takes the app's own voice out of the microphone | `windows/src/echo.rs` |
| Plays an answer without gaps | `live/voice_out.py` |
| One door, no repeats, states of a request | `server/broker.py` |
| An open question and the answer to it | `server/fast_session.py` (`OpenQuestion`) |
| Time and date from the PC's clock | `server/queue_session.py` (`tell_time`) |
| The latest file, files by name, rename | `fast/named.py`, `windows/src/win/files.rs` |
| Other ways to open an app that Windows refuses | `windows/src/launch.rs` |
| A window that hangs does not hold the app | `core/src/aside.rs` |
| Asks "go on?" on a long job | `server/dispatch.py`, `server/session.py` |
| Whole texts from a short request | `writing.py`, `fast/mail.py` |
| Hands a long text over at the pace the program reads it | `windows/src/win/paste.rs` |
| Allow, refuse or ask | `safety/gate.py` |
| Proof before "done" | `server/job.py`, `server/dispatch.py` |

<div dir="rtl">

# المعمارية

كيف WINDOLIVE مبني، من برا لجوا (بطريقة [C4](https://c4model.com))، على نسخة 0.9.20. أسماء الملفات في الجدول الإنجليزي فوق.

## الهيكل الكامل

![من كلامك إلى شاشتك، في صورة وحدة](full-structure-ar.png)

## المستوى 1: البرنامج ومن حوله

![البرنامج وأنت والنماذج وويندوز والمتصفح](1-context-ar.png)

## المستوى 2: الأجزاء الكبيرة

![العقل وبرنامج ويندوز وخادم MCP والجسر وإضافة المتصفح والملفات](2-containers-ar.png)

## المستوى 3: داخل العقل

![طريق طلبك من أول كلمة إلى «تم»](3-components-ar.png)

## المستوى 4: الكود، مع مثال

![كتابة إيميل، خطوة خطوة مع أسماء الملفات](4-code-ar.png)

</div>
