//! UI Automation on the bound target only: ElementFromHandleBuildCache on each
//! of the target's top-level windows with one cache request (control view,
//! subtree), then `uia::to_ax`. Field values are read afterwards for plain
//! text fields only; a password field, and anything under one, is never read.
//!
//! A Store app is read from its CoreWindow (winlist::owner), never from the
//! frame host that draws every Store app.
//!
//! Acting never touches the pointer: InvokePattern, TogglePattern,
//! SelectionItemPattern, ExpandCollapsePattern, ValuePattern.SetValue and
//! SetFocus on the element the session picked from the table, and as the last
//! press choice LegacyIAccessible DoDefaultAction (classic Win32 controls with
//! none of those patterns). One action is chosen in `uia::plan_act`; never a
//! password field.

use std::path::Path;
use std::time::{Duration, Instant};

use windolive_client_core::backend::{APP_BUSY, APP_SLOW, Accessibility, AxAction, TYPE_KEYS};
use windolive_client_core::privacy::{AxNode, TargetBinding};
use windolive_client_core::protocol::AxElement;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement,
    IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern, IUIAutomationLegacyIAccessiblePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTextPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
    TreeScope_Subtree, UIA_AutomationIdPropertyId, UIA_BoundingRectanglePropertyId, UIA_ClassNamePropertyId,
    UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId, UIA_HelpTextPropertyId, UIA_InvokePatternId,
    UIA_IsDialogPropertyId, UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId, UIA_LegacyIAccessiblePatternId,
    UIA_NamePropertyId, UIA_PROPERTY_ID, UIA_ProcessIdPropertyId, UIA_SelectionItemPatternId, UIA_TextPatternId,
    UIA_TogglePatternId, UIA_ValuePatternId, UIA_WindowIsModalPropertyId,
};
use windows::core::{BSTR, Interface};

use super::probe;
use crate::launch;
use crate::uia::{self, Patterns, UiaAct, UiaElement, property};
use crate::winlist;

// The pure module's ids are the SDK's: checked when this compiles for Windows.
const _: () = {
    assert!(UIA_BoundingRectanglePropertyId.0 == property::BOUNDING_RECTANGLE);
    assert!(UIA_ProcessIdPropertyId.0 == property::PROCESS_ID);
    assert!(UIA_ControlTypePropertyId.0 == property::CONTROL_TYPE);
    assert!(UIA_NamePropertyId.0 == property::NAME);
    assert!(UIA_IsEnabledPropertyId.0 == property::IS_ENABLED);
    assert!(UIA_AutomationIdPropertyId.0 == property::AUTOMATION_ID);
    assert!(UIA_HelpTextPropertyId.0 == property::HELP_TEXT);
    assert!(UIA_IsPasswordPropertyId.0 == property::IS_PASSWORD);
    assert!(UIA_ClassNamePropertyId.0 == property::CLASS_NAME);
    assert!(UIA_WindowIsModalPropertyId.0 == property::WINDOW_IS_MODAL);
    assert!(UIA_IsDialogPropertyId.0 == property::IS_DIALOG);
};

/// Bounds of one read, so a huge app cannot stall the session.
const MAX_NODES: usize = 3000;
const MAX_DEPTH: usize = 40;
/// One call to a program that does not answer ends after this long, and a
/// whole read, or the look before a press, after `READ_MOST_TIME`. Together
/// they stay under `aside::AX_WAIT`.
const CALL_MS: u32 = 1200;
const READ_MOST_TIME: Duration = Duration::from_millis(2500);
/// The same for the box the keyboard goes to, which the session reads itself.
const FOCUS_CALL_MS: u32 = 400;
/// UIA_E_TIMEOUT: the program did not answer in time.
const TIMED_OUT: i32 = 0x8013_1505_u32 as i32;

/// A UI Automation client whose calls end after `call_ms` when a program does
/// not answer. The time limits are IUIAutomation2's, which only the newer
/// class (Windows 8 on) has; without them a call waits about 20 s.
pub fn client(call_ms: u32) -> windows::core::Result<IUIAutomation> {
    // SAFETY: COM is initialized (MTA) by win::init on this thread.
    unsafe {
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
            .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))?;
        if let Ok(limits) = uia.cast::<IUIAutomation2>() {
            limits.SetConnectionTimeout(call_ms)?;
            limits.SetTransactionTimeout(call_ms)?;
        }
        Ok(uia)
    }
}

fn timed_out(e: &windows::core::Error) -> bool {
    e.code().0 == TIMED_OUT
}

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("uia: {what}: {e}")
}

/// A cached boolean property; false when it is not cached, not supported or
/// not a boolean.
unsafe fn cached_bool(e: &IUIAutomationElement, id: i32) -> bool {
    // SAFETY: a cached read on an element from this thread's UIA client.
    unsafe { e.GetCachedPropertyValue(UIA_PROPERTY_ID(id)) }
        .ok()
        .and_then(|v| bool::try_from(&v).ok())
        .unwrap_or(false)
}

pub struct WinAx {
    /// Background mode (#747): focus-stealing UIA actions are refused.
    background: bool,
    uia: IUIAutomation,
    cache: IUIAutomationCacheRequest,
    /// Live elements of the last read, indexed by `UiaElement::handle`.
    store: Vec<IUIAutomationElement>,
    last: Vec<UiaElement>,
    /// When the read or press that runs now has taken too long.
    until: Instant,
}

/// The most text read back from the box the keyboard goes to. A longer
/// document cannot be checked (the typed part may be past it).
const READ_MOST: i32 = 200_000;

/// The text of the page or box that has the keyboard focus, for checking
/// what was typed (`backend::typed_state`). None for a password, for a
/// document longer than [`READ_MOST`], and when the program does not say.
/// It stays in this process.
pub fn focused_text() -> Option<String> {
    // SAFETY: COM is initialized (MTA) by win::init; reads of the focused
    // element, which may be gone at any call (an error, so None).
    unsafe {
        let uia = client(FOCUS_CALL_MS).ok()?;
        let focused = uia.GetFocusedElement().ok()?;
        if focused.CurrentIsPassword().ok()?.as_bool() {
            return None;
        }
        let text = if let Ok(p) = focused.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) {
            p.DocumentRange().ok()?.GetText(READ_MOST).ok()?.to_string()
        } else {
            focused
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()?
                .CurrentValue()
                .ok()?
                .to_string()
        };
        (text.chars().count() < READ_MOST as usize).then_some(text)
    }
}

/// Typed one key at a time, more would outlast the brain's wait.
const TYPE_MOST: usize = 1000;

impl WinAx {
    /// The keyboard goes to a page or text box of `target`.
    fn page_has_focus(&self, target: TargetBinding) -> bool {
        // SAFETY: reads of the focused element, which may be gone (an error).
        unsafe {
            self.uia.GetFocusedElement().is_ok_and(|f| {
                f.CurrentProcessId().is_ok_and(|p| p as u32 == target.pid)
                    && f.CurrentControlType()
                        .is_ok_and(|t| matches!(uia::role(t.0), "document" | "field"))
            })
        }
    }

    /// The answer to an insert into a word processor's page that takes text
    /// from the keyboard only: the session types it, once the page has the
    /// keyboard focus. Nothing was changed.
    fn by_keys(&self, live: &IUIAutomationElement, target: TargetBinding, action: &AxAction) -> String {
        if matches!(action, AxAction::Insert(t) if t.chars().count() > TYPE_MOST) {
            return format!("field_no_text: at most {TYPE_MOST} characters at a time here");
        }
        // SAFETY: a live element of the bound target. Word may refuse the
        // focus its page already has.
        unsafe {
            let _ = live.SetFocus();
        }
        if self.page_has_focus(target) {
            TYPE_KEYS.into()
        } else {
            "field_no_text: the page does not have the keyboard focus".into()
        }
    }

    pub fn new(background: bool) -> Result<WinAx, String> {
        // SAFETY: COM is initialized (MTA) by win::init.
        unsafe {
            let uia = client(CALL_MS).map_err(err("CUIAutomation"))?;
            let cache = uia.CreateCacheRequest().map_err(err("cache request"))?;
            for id in property::CACHED {
                cache.AddProperty(UIA_PROPERTY_ID(id)).map_err(err("cache property"))?;
            }
            for id in property::DIALOG {
                // An older system refuses IsDialog: the others still tell a dialog.
                let _ = cache.AddProperty(UIA_PROPERTY_ID(id));
            }
            cache.SetTreeScope(TreeScope_Subtree).map_err(err("tree scope"))?;
            cache
                .SetTreeFilter(&uia.ControlViewCondition().map_err(err("control view"))?)
                .map_err(err("tree filter"))?;
            Ok(WinAx {
                background,
                uia,
                cache,
                store: Vec::new(),
                last: Vec::new(),
                until: Instant::now(),
            })
        }
    }

    /// One cached element to the pure struct; its value read only when allowed.
    fn read(&mut self, e: &IUIAutomationElement, under_password: bool, depth: usize) -> Result<UiaElement, String> {
        // Each field's value is a call of its own to the program.
        if Instant::now() >= self.until {
            return Err(APP_SLOW.into());
        }
        // SAFETY: cached reads on an element from this thread's UIA client.
        unsafe {
            let control_type = e.CachedControlType().map(|c| c.0).unwrap_or(0); // unknown: "group", never listed as a control
            let is_password = e.CachedIsPassword().map(|b| b.as_bool()).unwrap_or(true); // unknown: treat as secret
            let r = e.CachedBoundingRectangle().unwrap_or_default();
            let mut out = UiaElement {
                handle: self.store.len(),
                control_type,
                name: e.CachedName().map(|s| s.to_string()).unwrap_or_default(),
                automation_id: e.CachedAutomationId().map(|s| s.to_string()).unwrap_or_default(),
                help_text: e.CachedHelpText().map(|s| s.to_string()).unwrap_or_default(),
                is_enabled: e.CachedIsEnabled().map(|b| b.as_bool()).unwrap_or(false),
                is_password,
                process_id: e.CachedProcessId().unwrap_or(0) as u32,
                class_name: e.CachedClassName().map(|s| s.to_string()).unwrap_or_default(),
                is_dialog: cached_bool(e, property::IS_DIALOG),
                is_modal: cached_bool(e, property::WINDOW_IS_MODAL),
                // Screen rect for now; mapped to frame pixels by `tree`.
                rect: [
                    r.left as i64,
                    r.top as i64,
                    (r.right - r.left) as i64,
                    (r.bottom - r.top) as i64,
                ],
                ..Default::default()
            };
            // A field that names itself a secret counts as one even when its
            // app leaves IsPassword unset: never read, never listed.
            out.is_password = uia::is_secret(&out);
            let is_password = out.is_password;
            self.store.push(e.clone());
            if uia::reads_value(control_type, is_password, under_password)
                && let Ok(p) = e.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                && let Ok(v) = p.CurrentValue()
            {
                out.value = Some(uia::clip_value(&v.to_string()));
            }
            if depth < MAX_DEPTH
                && self.store.len() < MAX_NODES
                && let Ok(children) = e.GetCachedChildren()
            {
                let n = children.Length().unwrap_or(0);
                for i in 0..n {
                    if self.store.len() >= MAX_NODES {
                        break;
                    }
                    if let Ok(c) = children.GetElement(i) {
                        let child = self.read(&c, under_password || is_password, depth + 1)?;
                        out.children.push(child);
                    }
                }
            }
            Ok(out)
        }
    }

    fn patterns(e: &IUIAutomationElement) -> Patterns {
        // SAFETY: pattern queries on a live element; failures mean "not supported".
        unsafe {
            Patterns {
                invoke: e
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .is_ok(),
                toggle: e
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .is_ok(),
                selection_item: e
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .is_ok(),
                expand_collapse: e
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .is_ok(),
                value: e
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .is_ok(),
                default_action: e
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.CurrentDefaultAction())
                    .is_ok_and(|a| !a.is_empty()),
            }
        }
    }
}

fn map_rects(e: &mut UiaElement, region: [f64; 4], frame: [u32; 2]) {
    let r = e.rect;
    e.rect = uia::frame_rect([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], region, frame);
    for c in &mut e.children {
        map_rects(c, region, frame);
    }
}

/// The windows that are open now. Windows answers this itself: no program is
/// asked, so the session's own loop may read it.
pub fn open_windows() -> Vec<(String, String, bool)> {
    // Top of the z-order first: the one in front leads.
    super::window::list()
        .into_iter()
        .map(|(_, w)| (launch::window_app(&w), w.title.clone(), w.minimized))
        .collect()
}

/// The app in front, read like `open_windows`.
pub fn front() -> Option<TargetBinding> {
    // SAFETY: a plain read of the foreground window.
    let hwnd = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    // A Store app is its CoreWindow's process, not the frame host's.
    let (pid, _) = probe::owner_of(hwnd);
    if pid == 0 || pid == std::process::id() {
        return None; // Windolive's own bar or dialog
    }
    Some(TargetBinding {
        pid,
        start_time: probe::start_time(pid)?,
    })
}

/// The program's file name, for the log on this PC.
pub fn app(target: TargetBinding) -> Option<String> {
    let path = probe::image_path(target.pid)?;
    Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
}

impl Accessibility for WinAx {
    fn tree(&mut self, target: TargetBinding, region: [f64; 4], frame: [u32; 2]) -> Result<Vec<AxNode>, String> {
        self.store.clear();
        self.last.clear();
        self.until = Instant::now() + READ_MOST_TIME;
        if probe::start_time(target.pid) != Some(target.start_time) {
            return Err("uia: the target app exited".into());
        }
        // Only the target's own top-level windows: no other process is read.
        // File Explorer's desktop and taskbars are left out (winlist::ax_windows).
        let windows = probe::windows();
        let classes: Vec<(isize, String)> = winlist::paint_order(&windows, target)
            .into_iter()
            .rev()
            .map(|(hwnd, _)| (hwnd, probe::class_name(probe::hwnd(hwnd))))
            .collect();
        let classes: Vec<(isize, &str)> = classes.iter().map(|(h, c)| (*h, c.as_str())).collect();
        for hwnd in winlist::ax_windows(&classes) {
            // A Store app is read from its CoreWindow: the frame around it
            // belongs to the frame host, and to_ax drops other processes' nodes.
            let (pid, root) = probe::owner_of(probe::hwnd(hwnd));
            if pid != target.pid {
                continue; // changed owner between the list and the read
            }
            // SAFETY: a window of the target, checked just above.
            let root = match unsafe { self.uia.ElementFromHandleBuildCache(probe::hwnd(root), &self.cache) } {
                Ok(r) => r,
                Err(e) if timed_out(&e) => return Err(APP_SLOW.into()),
                Err(_) => continue, // closed between the list and the read
            };
            let mut e = self.read(&root, false, 0)?;
            map_rects(&mut e, region, frame);
            self.last.push(e);
        }
        let start = probe::memo_start_time();
        Ok(self.last.iter().map(|e| uia::to_ax(e, &start)).collect())
    }

    fn act(&mut self, target: TargetBinding, element: &AxElement, action: &AxAction) -> Result<&'static str, String> {
        self.until = Instant::now() + READ_MOST_TIME;
        let start = probe::memo_start_time();
        let found = uia::locate(&self.last, element, &start, target)
            .ok_or("stale_target")?
            .clone();
        let live = self.store.get(found.handle).ok_or("stale_target")?.clone();
        let mut e = found;
        e.patterns = Self::patterns(&live);
        // Word's page: its text cannot be set, and it may refuse the focus it
        // already has.
        let page = !self.background
            && !e.is_password
            && uia::role(e.control_type) == "document"
            && probe::image_path(target.pid).is_some_and(|p| {
                Path::new(&p)
                    .file_name()
                    .is_some_and(|n| launch::writes(&n.to_string_lossy()))
            });
        // The current text, to append to (never read for a password field:
        // plan_act refuses those before anything is read or written).
        let current = if matches!(action, AxAction::Insert(_)) && !e.is_password {
            // SAFETY: ValuePattern on a live, non-password element of the target.
            unsafe {
                let p = live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .ok();
                if let Some(p) = &p
                    && p.CurrentIsReadOnly().map(|b| b.as_bool()).unwrap_or(true)
                {
                    if page {
                        return Err(self.by_keys(&live, target, action));
                    }
                    return Err("bad_command: the field is read-only".into());
                }
                p.and_then(|p| p.CurrentValue().ok()).map(|v| v.to_string())
            }
        } else {
            None
        };
        let act = match uia::plan_act(&e, action, current.as_deref(), self.background) {
            Err(_) if page && matches!(action, AxAction::Insert(_)) => return Err(self.by_keys(&live, target, action)),
            act => act?,
        };
        // The looks above took too long: whoever asked may have been told
        // already that nothing happened, so nothing does.
        if Instant::now() >= self.until {
            return Err(APP_BUSY.into());
        }
        // SAFETY: pattern calls on a live element of the bound target.
        let done = unsafe {
            match &act {
                UiaAct::Invoke => live
                    .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                    .and_then(|p| p.Invoke()),
                UiaAct::Toggle => live
                    .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                    .and_then(|p| p.Toggle()),
                UiaAct::Select => live
                    .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
                    .and_then(|p| p.Select()),
                UiaAct::Expand => live
                    .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
                    .and_then(|p| p.Expand()),
                UiaAct::DefaultAction => live
                    .GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(UIA_LegacyIAccessiblePatternId)
                    .and_then(|p| p.DoDefaultAction()),
                UiaAct::Focus => live.SetFocus(),
                UiaAct::SetValue(v) => live
                    .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.SetValue(&BSTR::from(v.as_str()))),
            }
        };
        if done.is_err() && page {
            match &act {
                UiaAct::SetValue(_) => return Err(self.by_keys(&live, target, action)),
                UiaAct::Focus if self.page_has_focus(target) => return Ok(act.via()),
                _ => {}
            }
        }
        done.map_err(|e| match &act {
            // It has the press and is busy, perhaps with that very press.
            _ if timed_out(&e) => APP_SLOW.into(),
            // Word's page has a value and does not let it be set.
            UiaAct::SetValue(_) => format!("field_no_text: this field takes typed text only ({:#010x})", e.code().0),
            _ => err("act")(e),
        })?;
        if let UiaAct::SetValue(v) = &act {
            // 0.9.12: a web page's box took the call and stayed empty, and
            // the job went on as if the text were there.
            // SAFETY: ValuePattern on a live element of the bound target.
            let kept = unsafe {
                live.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                    .and_then(|p| p.CurrentValue())
            }
            .map(|b| b.to_string());
            if let Ok(kept) = kept
                && !v.is_empty()
                && kept != *v
                && (kept.is_empty() || Some(&kept) == current.as_ref())
            {
                return Err("field_no_text: the field did not keep the text".into());
            }
        }
        Ok(act.via())
    }
}
