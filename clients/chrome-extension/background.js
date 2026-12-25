// Windolive page reader: the service worker.
//
// It holds one connection to the Windolive app on this computer (through
// Chrome's native messaging, which only starts the program the installer
// registered, and only for this extension). The app asks; this answers. A
// page is read only when the app asks for it, by running page.js in the tab
// in front. Nothing is sent anywhere else, and nothing is kept.

const HOST = "com.windolive.page";
const RETRY_MINUTES = 0.5;
let port = null;

function connect() {
  if (port) return;
  let p;
  try {
    p = chrome.runtime.connectNative(HOST);
  } catch (_) {
    return; // the app is not installed: the alarm tries again
  }
  port = p;
  p.onMessage.addListener((m) => {
    answer(m).then((r) => {
      try {
        p.postMessage({ id: m.id, ...r });
      } catch (_) {
        /* the app went away while the page was read */
      }
    });
  });
  p.onDisconnect.addListener(() => {
    void chrome.runtime.lastError; // read, so Chrome does not log it
    if (port === p) port = null;
  });
  p.postMessage({ hello: 1, version: chrome.runtime.getManifest().version });
}

// The tab the person is looking at in this profile: the active tab of the
// window that last had the focus.
async function frontTab() {
  const w = await chrome.windows.getLastFocused({ populate: true, windowTypes: ["normal"] });
  const tab = (w.tabs || []).find((t) => t.active);
  return tab ? { tab, focused: w.focused && w.state !== "minimized" } : null;
}

async function inPage(tabId, message) {
  await chrome.scripting.executeScript({ target: { tabId }, files: ["page.js"] });
  const [r] = await chrome.scripting.executeScript({
    target: { tabId },
    func: (m) => globalThis.__windolivePage.handle(m),
    args: [message],
  });
  return r && r.result ? r.result : { ok: false, error: "page_no_answer" };
}

async function answer(m) {
  try {
    const front = await frontTab();
    if (!front) return { ok: false, error: "no_tab" };
    if (m.op === "read") {
      const r = await inPage(front.tab.id, { op: "read" });
      return r.ok ? { ...r, tab: front.tab.id, focused: front.focused } : r;
    }
    if (m.op === "act") {
      // The element numbers belong to one read of one tab: a tab that was
      // switched since is not acted on.
      if (m.tab !== front.tab.id) return { ok: false, error: "stale_target" };
      return await inPage(front.tab.id, m);
    }
    return { ok: false, error: "bad_op" };
  } catch (e) {
    // chrome:// pages, the Web Store and PDF viewers cannot be read.
    return { ok: false, error: "page_closed_to_extensions", detail: String(e && e.message).slice(0, 120) };
  }
}

chrome.runtime.onInstalled.addListener(() => chrome.alarms.create("windolive", { periodInMinutes: RETRY_MINUTES }));
chrome.runtime.onStartup.addListener(() => chrome.alarms.create("windolive", { periodInMinutes: RETRY_MINUTES }));
// An open native port keeps the worker alive; when the app is closed the
// alarm brings the connection back within half a minute of it starting.
chrome.alarms.onAlarm.addListener(connect);
connect();
