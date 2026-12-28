//! The UI Automation COM engine.
//!
//! COM lives on one dedicated MTA thread. The rest of the program talks to it
//! through a channel of requests, so raw COM pointers never cross threads.
//!
//! Every call follows the same discipline: walk the target window's subtree
//! with a single cache request (one cross-process round trip instead of
//! hundreds; with a time limit one for each visible element, because only that
//! can stop in time), read only cached properties, and re-locate the exact element by
//! runtime id before acting on it - an app that changed under us gets a
//! `StaleTarget` refusal, never a misclick.

use crate::tree::{plan_act, ActPlan, RawElement, UiaAction, UiaElement, Wanted};
use crossbeam_channel::{unbounded, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};
use thiserror::Error;

#[derive(Debug, Error, Clone, PartialEq)]
pub enum UiaError {
    #[error("COM failure: {0}")]
    Com(String),
    #[error("the element is gone (the app changed)")]
    StaleTarget,
    #[error("the element cannot be acted on: {0}")]
    Unsupported(String),
    #[error("the UIA thread did not answer")]
    NoAnswer,
}

/// A handle to the COM thread.
pub struct UiaEngine {
    tx: Sender<(Instant, UiaRequest)>,
    /// When the COM thread began the request that it works on.
    busy: Busy,
}

type Busy = Arc<parking_lot::Mutex<Option<Instant>>>;

/// A shared engine that works on one request for this long is not waited for.
const STUCK: Duration = Duration::from_secs(5);

/// What a read of a window must give.
#[derive(Debug, Clone, Default)]
pub struct Look {
    pub max: usize,
    /// What stays when the list is cut at `max`. None: the reading order.
    pub wanted: Option<Wanted>,
    /// After this time the read gives what it found. None: all of the window,
    /// also when it takes long.
    pub within: Option<Duration>,
    /// A read that began after this is taken again, with no new one.
    pub since: Option<Instant>,
}

/// The controls of a window.
#[derive(Debug, Clone, Default)]
pub struct Table {
    pub elements: Vec<UiaElement>,
    /// The time was over before the whole visible part was read.
    pub is_cut: bool,
}

type Reply<T> = Sender<Result<T, UiaError>>;

enum UiaRequest {
    Tree {
        hwnd: isize,
        look: Look,
        reply: Reply<Table>,
    },
    Act {
        hwnd: isize,
        target: Box<UiaElement>,
        action: UiaAction,
        value: Option<String>,
        reply: Reply<()>,
    },
    Holder {
        hwnd: isize,
        target: Box<UiaElement>,
        reply: Reply<Option<UiaElement>>,
    },
    Focus {
        reply: Reply<Focus>,
    },
    Text {
        hwnd: isize,
        max: i32,
        end: i32,
        reply: Reply<String>,
    },
    Under {
        at: Option<(i32, i32)>,
        reply: Reply<Vec<Named>>,
    },
    PasswordRects {
        hwnds: Vec<isize>,
        mask_labeled_secrets: bool,
        reply: Reply<Vec<bluemoon_core::types::Rect>>,
    },
}

/// The kind and the name of a control.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub role: String,
    pub name: String,
    pub is_password: bool,
}

/// What has the keyboard focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    /// A field for text.
    TextBox,
    /// The address bar of a browser. Words for a page must not go there.
    AddressBar,
    /// A document: an editor, or a page with no field in use.
    Document,
    Other,
}

impl UiaEngine {
    /// Start the COM thread and wait until UIA answered once.
    pub fn spawn() -> Result<Self, UiaError> {
        let (tx, rx) = unbounded::<(Instant, UiaRequest)>();
        let busy = Busy::default();
        let thread_busy = busy.clone();
        let (ready_tx, ready_rx) = crossbeam_channel::bounded::<Result<(), UiaError>>(1);
        std::thread::Builder::new()
            .name("bluemoon-uia".into())
            .spawn(move || com_thread(rx, ready_tx, thread_busy))
            .map_err(|e| UiaError::Com(e.to_string()))?;
        match ready_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(())) => Ok(Self { tx, busy }),
            Ok(Err(e)) => Err(e),
            Err(_) => Err(UiaError::NoAnswer),
        }
    }

    /// The engine that all tasks use. A browser makes its list at the first
    /// question, and a new engine for each task pays its start again. An engine
    /// that a hanging window holds is replaced.
    pub fn shared() -> Result<Arc<Self>, UiaError> {
        static SHARED: parking_lot::Mutex<Option<Arc<UiaEngine>>> = parking_lot::Mutex::new(None);
        let mut shared = SHARED.lock();
        if let Some(engine) = shared.as_ref().filter(|e| !e.is_stuck()) {
            return Ok(engine.clone());
        }
        let engine = Arc::new(Self::spawn()?);
        *shared = Some(engine.clone());
        Ok(engine)
    }

    fn is_stuck(&self) -> bool {
        self.busy.lock().is_some_and(|at| at.elapsed() > STUCK)
    }

    /// Send one request and wait at most `limit` for its answer.
    fn ask<T>(
        &self,
        limit: Duration,
        request: impl FnOnce(crossbeam_channel::Sender<Result<T, UiaError>>) -> UiaRequest,
    ) -> Result<T, UiaError> {
        let (reply, rx) = crossbeam_channel::bounded(1);
        self.tx
            .send((Instant::now() + limit, request(reply)))
            .map_err(|_| UiaError::NoAnswer)?;
        rx.recv_timeout(limit).map_err(|_| UiaError::NoAnswer)?
    }

    /// The numbered element table for a window, in reading order.
    pub fn tree(&self, hwnd: isize, max: usize) -> Result<Vec<UiaElement>, UiaError> {
        let look = Look {
            max,
            ..Look::default()
        };
        self.look(hwnd, look).map(|table| table.elements)
    }

    /// The same, with a limit for its time and a choice of what stays.
    pub fn look(&self, hwnd: isize, look: Look) -> Result<Table, UiaError> {
        self.look_within(hwnd, look, Duration::from_secs(20))
    }

    /// The same, for a caller that cannot wait for the request before it.
    pub fn look_within(&self, hwnd: isize, look: Look, wait: Duration) -> Result<Table, UiaError> {
        self.ask(wait, |reply| UiaRequest::Tree { hwnd, look, reply })
    }

    /// Read a window now and keep the result on this PC, in this thread, for a
    /// later `look` with `since`. It does not wait.
    pub fn read_ahead(&self, hwnd: isize, within: Duration) {
        let (reply, _) = crossbeam_channel::bounded(1);
        let look = Look {
            within: Some(within),
            ..Look::default()
        };
        let request = UiaRequest::Tree { hwnd, look, reply };
        let _ = self.tx.send((Instant::now() + within, request));
    }

    /// What has the keyboard focus now, on the whole PC.
    pub fn focus(&self) -> Result<Focus, UiaError> {
        self.ask(Duration::from_secs(2), |reply| UiaRequest::Focus { reply })
    }

    /// The text of the page or the document in a window, up to `max` characters.
    pub fn text(&self, hwnd: isize, max: i32) -> Result<String, UiaError> {
        self.text_with_end(hwnd, max, 0)
    }

    /// The first `max` characters, and for a longer text also its last `end`
    /// characters after them.
    pub fn text_with_end(&self, hwnd: isize, max: i32, end: i32) -> Result<String, UiaError> {
        self.ask(Duration::from_secs(3), |reply| UiaRequest::Text {
            hwnd,
            max,
            end,
            reply,
        })
    }

    /// The control at a position on the screen now, and the controls around it.
    /// With no position: the control that has the keyboard focus.
    pub fn under(&self, at: Option<(i32, i32)>) -> Result<Vec<Named>, UiaError> {
        self.ask(Duration::from_secs(2), |reply| UiaRequest::Under {
            at,
            reply,
        })
    }

    /// Collect on-screen bounding rectangles for all password fields (uncapped)
    /// across the supplied top-level window handles. When `mask_labeled_secrets`
    /// is true, also includes `Edit`/`ComboBox` controls whose name matches
    /// [`crate::tree::is_labeled_secret`]. Fails closed on COM error or timeout.
    pub fn password_rects(
        &self,
        hwnds: &[isize],
        mask_labeled_secrets: bool,
        timeout: Duration,
    ) -> Result<Vec<bluemoon_core::types::Rect>, UiaError> {
        if hwnds.is_empty() {
            return Ok(Vec::new());
        }
        self.ask(timeout, |reply| UiaRequest::PasswordRects {
            hwnds: hwnds.to_vec(),
            mask_labeled_secrets,
            reply,
        })
    }

    /// The link or button that holds this text of the last table. None: the
    /// text lies in no such control.
    pub fn holder(&self, hwnd: isize, text: &UiaElement) -> Result<Option<UiaElement>, UiaError> {
        self.ask(Duration::from_secs(2), |reply| UiaRequest::Holder {
            hwnd,
            target: Box::new(text.clone()),
            reply,
        })
    }

    /// Act on one element from the last table. Fails with StaleTarget if
    /// the app changed since the table was read.
    pub fn act(
        &self,
        hwnd: isize,
        target: &UiaElement,
        action: UiaAction,
        value: Option<&str>,
    ) -> Result<(), UiaError> {
        self.ask(Duration::from_secs(20), |reply| UiaRequest::Act {
            hwnd,
            target: Box::new(target.clone()),
            action,
            value: value.map(str::to_string),
            reply,
        })
    }
}

/// The next request whose caller still waits.
fn next_live<T>(rx: &crossbeam_channel::Receiver<(Instant, T)>) -> Option<T> {
    loop {
        let (until, request) = rx.recv().ok()?;
        // A request that timed out must not run later: it delays the next one,
        // and an action would happen after its caller said that it failed.
        if Instant::now() < until {
            return Some(request);
        }
    }
}

// ---------------------------------------------------------------------------
// COM side (only compiled on Windows)
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn com_thread(
    rx: crossbeam_channel::Receiver<(Instant, UiaRequest)>,
    ready: Sender<Result<(), UiaError>>,
    busy: Busy,
) {
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
    // SAFETY: MTA init on this dedicated thread; balanced by CoUninitialize.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr.is_err() {
        let _ = ready.send(Err(UiaError::Com(format!("CoInitializeEx: {hr:?}"))));
        return;
    }
    match win::Automation::new() {
        Ok(mut automation) => {
            let _ = ready.send(Ok(()));
            while let Some(req) = next_live(&rx) {
                *busy.lock() = Some(Instant::now());
                match req {
                    UiaRequest::Tree { hwnd, look, reply } => {
                        let _ = reply.send(automation.look(hwnd, &look));
                    }
                    UiaRequest::Holder {
                        hwnd,
                        target,
                        reply,
                    } => {
                        let _ = reply.send(automation.holder(hwnd, &target));
                    }
                    UiaRequest::Focus { reply } => {
                        let _ = reply.send(automation.focus());
                    }
                    UiaRequest::Text {
                        hwnd,
                        max,
                        end,
                        reply,
                    } => {
                        let _ = reply.send(automation.text(hwnd, (max, end)));
                    }
                    UiaRequest::Under { at, reply } => {
                        let _ = reply.send(automation.under(at));
                    }
                    UiaRequest::PasswordRects {
                        hwnds,
                        mask_labeled_secrets,
                        reply,
                    } => {
                        let _ = reply.send(automation.password_rects(&hwnds, mask_labeled_secrets));
                    }
                    UiaRequest::Act {
                        hwnd,
                        target,
                        action,
                        value,
                        reply,
                    } => {
                        let _ = reply.send(automation.act(hwnd, &target, action, value.as_deref()));
                    }
                }
                *busy.lock() = None;
            }
        }
        Err(e) => {
            let _ = ready.send(Err(e));
        }
    }
    // SAFETY: balances the CoInitializeEx above.
    unsafe { CoUninitialize() };
}

#[cfg(not(windows))]
fn com_thread(
    _rx: crossbeam_channel::Receiver<(Instant, UiaRequest)>,
    ready: Sender<Result<(), UiaError>>,
    _busy: Busy,
) {
    let _ = ready.send(Err(UiaError::Com("UI Automation is Windows-only".into())));
}

#[cfg(windows)]
mod win {
    use super::*;

    use std::collections::VecDeque;
    use windows::core::{Interface, BSTR};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::SAFEARRAY;
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::System::Ole::{
        SafeArrayAccessData, SafeArrayDestroy, SafeArrayGetLBound, SafeArrayGetUBound,
        SafeArrayUnaccessData,
    };
    use windows::Win32::UI::Accessibility::{
        AutomationElementMode_Full, CUIAutomation, CUIAutomation8, IUIAutomation, IUIAutomation2,
        IUIAutomationCacheRequest, IUIAutomationCondition, IUIAutomationElement,
        IUIAutomationElementArray, IUIAutomationExpandCollapsePattern, IUIAutomationInvokePattern,
        IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
        TreeScope_Children, TreeScope_Element, TreeScope_Subtree, UIA_AutomationIdPropertyId,
        UIA_BoundingRectanglePropertyId, UIA_ControlTypePropertyId, UIA_ExpandCollapsePatternId,
        UIA_InvokePatternId, UIA_IsControlElementPropertyId, UIA_IsEnabledPropertyId,
        UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId, UIA_NamePropertyId,
        UIA_RuntimeIdPropertyId, UIA_SelectionItemIsSelectedPropertyId, UIA_SelectionItemPatternId,
        UIA_TogglePatternId, UIA_ToggleToggleStatePropertyId, UIA_ValuePatternId,
        UIA_ValueValuePropertyId, UIA_E_ELEMENTNOTAVAILABLE,
    };

    pub struct Automation {
        uia: IUIAutomation,
        /// The same object, when it lets a call have a time limit.
        limits: Option<IUIAutomation2>,
        /// The usual limit of a call, in milliseconds.
        usual: u32,
        cache: IUIAutomationCacheRequest,
        /// For a walk piece by piece, which also meets elements that are no controls.
        piece_cache: IUIAutomationCacheRequest,
        password_cache: IUIAutomationCacheRequest,
        condition: IUIAutomationCondition,
        visible: IUIAutomationCondition,
        password_condition: IUIAutomationCondition,
        last: Option<Walk>,
        /// The time that the newest table could take.
        within: Option<Duration>,
    }

    /// The newest walk of a window. Its elements are live handles.
    struct Walk {
        hwnd: isize,
        began: Instant,
        /// When a table was last made from it.
        used: Instant,
        elements: Vec<IUIAutomationElement>,
        is_cut: bool,
        /// False after an action: then the window can be different.
        is_new: bool,
    }

    /// The page text belongs to the table that was made this short time ago.
    const TEXT_AFTER_TABLE: Duration = Duration::from_secs(2);
    const TEXT_WALK: Duration = Duration::from_secs(2);
    const TEXT_READ: Duration = Duration::from_secs(1);
    /// A window with fewer elements than this has nothing to work with.
    const FEW: usize = 4;

    fn com_err(e: windows::core::Error) -> UiaError {
        UiaError::Com(e.to_string())
    }

    impl Automation {
        pub fn new() -> Result<Self, UiaError> {
            // SAFETY: COM is initialized on this thread; all calls stay here.
            let uia: IUIAutomation = unsafe {
                CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                    .or_else(|_| CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER))
                    .map_err(com_err)?
            };
            let limits = uia.cast::<IUIAutomation2>().ok();
            let usual = limits
                .as_ref()
                .and_then(|l| unsafe { l.TransactionTimeout() }.ok())
                .unwrap_or(20_000);
            let cache = unsafe { uia.CreateCacheRequest().map_err(com_err)? };
            unsafe {
                cache
                    .SetAutomationElementMode(AutomationElementMode_Full)
                    .map_err(com_err)?;
                // The search below finds each element by itself. With the subtree of
                // each element too, the answer grows so much that Windows refuses it.
                cache.SetTreeScope(TreeScope_Element).map_err(com_err)?;
                for p in [
                    UIA_NamePropertyId,
                    UIA_AutomationIdPropertyId,
                    UIA_ControlTypePropertyId,
                    UIA_BoundingRectanglePropertyId,
                    UIA_IsEnabledPropertyId,
                    UIA_IsPasswordPropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_ValueValuePropertyId,
                    UIA_RuntimeIdPropertyId,
                    UIA_SelectionItemIsSelectedPropertyId,
                    UIA_ToggleToggleStatePropertyId,
                ] {
                    cache.AddProperty(p).map_err(com_err)?;
                }
                cache.AddPattern(UIA_ValuePatternId).map_err(com_err)?;
            }
            let piece_cache = unsafe {
                let pieces = cache.Clone().map_err(com_err)?;
                pieces
                    .AddProperty(UIA_IsControlElementPropertyId)
                    .map_err(com_err)?;
                pieces
            };
            // The control view condition AND not-offscreen prunes hidden nodes
            // in-process before COM marshaling; fall back to ControlViewCondition
            // if the property/and condition fails.
            let control_view = unsafe { uia.ControlViewCondition().map_err(com_err)? };
            let not_offscreen = unsafe {
                uia.CreatePropertyCondition(
                    UIA_IsOffscreenPropertyId,
                    &windows::core::VARIANT::from(false),
                )
            };
            let (condition, visible) = match not_offscreen {
                Ok(cond) => (
                    unsafe { uia.CreateAndCondition(&control_view, &cond) }.unwrap_or(control_view),
                    cond,
                ),
                Err(_) => (control_view.clone(), control_view),
            };
            let password_cache = unsafe { uia.CreateCacheRequest().map_err(com_err)? };
            unsafe {
                password_cache
                    .SetAutomationElementMode(AutomationElementMode_Full)
                    .map_err(com_err)?;
                password_cache
                    .SetTreeScope(TreeScope_Element)
                    .map_err(com_err)?;
                for p in [
                    UIA_BoundingRectanglePropertyId,
                    UIA_IsOffscreenPropertyId,
                    UIA_NamePropertyId,
                    UIA_ControlTypePropertyId,
                ] {
                    password_cache.AddProperty(p).map_err(com_err)?;
                }
            }
            let password_condition = unsafe {
                let is_pw = uia
                    .CreatePropertyCondition(
                        UIA_IsPasswordPropertyId,
                        &windows::core::VARIANT::from(true),
                    )
                    .map_err(com_err)?;
                let not_offscreen = uia.CreatePropertyCondition(
                    UIA_IsOffscreenPropertyId,
                    &windows::core::VARIANT::from(false),
                );
                match not_offscreen {
                    Ok(cond) => uia.CreateAndCondition(&is_pw, &cond).unwrap_or(is_pw),
                    Err(_) => is_pw,
                }
            };
            Ok(Self {
                uia,
                limits,
                usual,
                cache,
                piece_cache,
                password_cache,
                condition,
                visible,
                password_condition,
                last: None,
                within: None,
            })
        }

        fn root(&self, hwnd: isize) -> Result<IUIAutomationElement, UiaError> {
            let hwnd = HWND(hwnd as *mut core::ffi::c_void);
            // SAFETY: hwnd is a live window handle supplied by the caller.
            unsafe {
                self.uia
                    .ElementFromHandleBuildCache(hwnd, &self.cache)
                    .map_err(com_err)
            }
        }

        fn walk(&self, root: &IUIAutomationElement) -> Result<Vec<IUIAutomationElement>, UiaError> {
            // SAFETY: cached walk of an initialized element.
            let array: IUIAutomationElementArray = unsafe {
                root.FindAllBuildCache(TreeScope_Subtree, &self.condition, &self.cache)
                    .map_err(com_err)?
            };
            let len = unsafe { array.Length().map_err(com_err)? };
            let mut out = Vec::with_capacity(len as usize);
            for i in 0..len {
                if let Ok(el) = unsafe { array.GetElement(i) } {
                    out.push(el);
                }
            }
            Ok(out)
        }

        /// Give each later call at most this time. None: the usual limit.
        fn limit(&self, time: Option<Duration>) {
            const LEAST: u32 = 20;
            let Some(limits) = &self.limits else { return };
            let ms = time.map_or(self.usual, |t| {
                u32::try_from(t.as_millis())
                    .unwrap_or(self.usual)
                    .max(LEAST)
            });
            // SAFETY: a plain setting of our own object.
            if let Err(e) = unsafe { limits.SetTransactionTimeout(ms) } {
                tracing::debug!("no time limit for UI Automation: {e}");
            }
        }

        /// All elements of a window, or after `within` what is found of the
        /// visible part. True: it is not complete.
        fn walk_within(
            &self,
            hwnd: isize,
            within: Option<Duration>,
        ) -> Result<(Vec<IUIAutomationElement>, bool), UiaError> {
            let Some(within) = within else {
                let root = self.root(hwnd)?;
                return Ok((self.walk(&root)?, false));
            };
            let until = Instant::now() + within;
            let mut found = self.walk_visible(hwnd, until);
            // Some programs say that a panel is not visible, but its buttons are.
            if matches!(&found, Ok((elements, false)) if elements.len() < FEW) {
                let whole = self.root(hwnd).and_then(|root| self.walk(&root));
                found = whole.map(|elements| (elements, false)).or(found);
            }
            self.limit(None);
            found
        }

        /// Ask for the children of each visible element. A long page is mostly
        /// below the screen, and this does not go there. One question for the
        /// whole tree cannot end early: the program works on it to the end, also
        /// after a time limit, and answers nothing else.
        fn walk_visible(
            &self,
            hwnd: isize,
            until: Instant,
        ) -> Result<(Vec<IUIAutomationElement>, bool), UiaError> {
            let left = || until.saturating_duration_since(Instant::now());
            self.limit(Some(left()));
            let root = self.root(hwnd)?;
            let mut elements = vec![root.clone()];
            let mut open = VecDeque::from([(root, false)]);
            let mut is_cut = false;
            while let Some((parent, in_page)) = open.pop_front() {
                if left().is_zero() {
                    is_cut = true;
                    break;
                }
                self.limit(Some(left()));
                // SAFETY: COM calls on the COM thread; each result is checked.
                let children = unsafe {
                    parent.FindAllBuildCache(TreeScope_Children, &self.visible, &self.piece_cache)
                };
                let children = match children {
                    Ok(children) => children,
                    Err(e) => {
                        // An element that went away in the meantime is no gap.
                        is_cut |= e.code().0 as u32 != UIA_E_ELEMENTNOTAVAILABLE;
                        continue;
                    }
                };
                let count = unsafe { children.Length() }.unwrap_or(0);
                let mut inside = Vec::new();
                for i in 0..count {
                    let Ok(child) = (unsafe { children.GetElement(i) }) else {
                        continue;
                    };
                    // SAFETY: cached reads.
                    let (kind, is_control) = unsafe {
                        (
                            control_type_name(child.CachedControlType().unwrap_or_default()),
                            child.CachedIsControlElement().is_ok_and(|c| c.as_bool()),
                        )
                    };
                    if is_control {
                        elements.push(child.clone());
                    }
                    // A text has only its own lines below it.
                    if kind != "Text" {
                        inside.push((child, in_page || kind == "Document"));
                    }
                }
                // The page comes before the buttons of the browser.
                for (child, in_page) in inside.into_iter().rev() {
                    if in_page {
                        open.push_front((child, in_page));
                    } else {
                        open.push_back((child, in_page));
                    }
                }
            }
            if is_cut && elements.len() < 2 {
                return Err(UiaError::Com("the window answers too slowly".into()));
            }
            Ok((elements, is_cut))
        }

        /// Cached properties only: one bulk read, no per-element round trips.
        fn cheap(&self, el: &IUIAutomationElement) -> RawElement {
            let get_str = |f: &dyn Fn() -> windows::core::Result<BSTR>| {
                f().map(|b| b.to_string()).unwrap_or_default()
            };
            let name = get_str(&|| unsafe { el.CachedName() });
            let automation_id = get_str(&|| unsafe { el.CachedAutomationId() });
            let control_type = unsafe { el.CachedControlType() }.unwrap_or_default();
            let rect = unsafe { el.CachedBoundingRectangle() }
                .map(|r| {
                    bluemoon_core::types::Rect::new(
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                    )
                })
                .unwrap_or_default();
            let enabled = unsafe { el.CachedIsEnabled() }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            let is_password = unsafe { el.CachedIsPassword() }
                .map(|b| b.as_bool())
                .unwrap_or(false);
            let offscreen = unsafe { el.CachedIsOffscreen() }
                .map(|b| b.as_bool())
                .unwrap_or(true);
            RawElement {
                role: control_type_name(control_type),
                name,
                automation_id,
                value: None,
                rect,
                enabled,
                is_password,
                offscreen,
                patterns: Vec::new(),
                runtime_id: Vec::new(),
                dialog: None,
                ancestor: None,
            }
        }

        /// The value of a plain (never password) field, from the cached
        /// value pattern (no cross-process RPC).
        fn value_of(&self, el: &IUIAutomationElement) -> Option<String> {
            let vp =
                unsafe { el.GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
                    .ok()?;
            unsafe { vp.CachedValue() }.ok().map(|b| b.to_string())
        }

        /// Read runtime id from the cache request first; fall back to a live
        /// `GetRuntimeId` call only if missing/empty.
        fn cached_runtime_id(&self, el: &IUIAutomationElement) -> Vec<i32> {
            if let Ok(var) = unsafe { el.GetCachedPropertyValue(UIA_RuntimeIdPropertyId) } {
                let raw = var.as_raw();
                // SAFETY: `raw` is a valid VARIANT returned by GetCachedPropertyValue;
                // `var` owns the SAFEARRAY and frees it on drop, so we read without destroying.
                unsafe {
                    if raw.Anonymous.Anonymous.vt == (0x2000 | 3) {
                        let sa = raw.Anonymous.Anonymous.Anonymous.parray as *mut SAFEARRAY;
                        let ids = runtime_id_from_safearray_ref(sa);
                        if !ids.is_empty() {
                            return ids;
                        }
                    }
                }
            }
            unsafe { el.GetRuntimeId() }
                .map(|sa| unsafe { runtime_id_vec(sa) })
                .unwrap_or_default()
        }

        /// Which actionable patterns this one element exposes (current, not
        /// cached - only ever called for the single element being acted on).
        fn patterns_of(&self, el: &IUIAutomationElement) -> Vec<String> {
            let mut patterns = Vec::new();
            if unsafe { el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId) }
                .is_ok()
            {
                patterns.push("invoke".to_string());
            }
            if unsafe { el.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId) }
                .is_ok()
            {
                patterns.push("toggle".to_string());
            }
            if unsafe {
                el.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                    UIA_SelectionItemPatternId,
                )
            }
            .is_ok()
            {
                patterns.push("selection".to_string());
            }
            if unsafe {
                el.GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                    UIA_ExpandCollapsePatternId,
                )
            }
            .is_ok()
            {
                patterns.push("expand".to_string());
            }
            if unsafe { el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) }
                .is_ok()
            {
                patterns.push("value".to_string());
            }
            patterns
        }

        /// The state of a check box or a radio button, from the walk.
        fn is_on(el: &IUIAutomationElement) -> Option<bool> {
            // SAFETY: cached reads on the COM thread. With `true`, a control
            // without the property gives an error or no number.
            unsafe {
                let toggle = el
                    .GetCachedPropertyValueEx(UIA_ToggleToggleStatePropertyId, true)
                    .ok();
                if let Some(state) = toggle.as_ref().and_then(|v| i32::try_from(v).ok()) {
                    return Some(state == 1);
                }
                let selected = el
                    .GetCachedPropertyValueEx(UIA_SelectionItemIsSelectedPropertyId, true)
                    .ok()?;
                bool::try_from(&selected).ok()
            }
        }

        /// The text of the largest document in these elements. None when no
        /// document answers. The size is the most characters of its start and
        /// of its end.
        fn longest_text(elements: &[IUIAutomationElement], size: (i32, i32)) -> Option<String> {
            use windows::Win32::UI::Accessibility::{
                IUIAutomationTextPattern, IUIAutomationTextRange, UIA_TextPatternId,
            };
            let mut range_of_best: Option<IUIAutomationTextRange> = None;
            let until = Instant::now() + TEXT_READ;
            let mut best: Option<String> = None;
            let mut has_document = false;
            for el in elements {
                // SAFETY: COM calls on the COM thread; each result is checked.
                let text = unsafe {
                    let kind = control_type_name(el.CachedControlType().unwrap_or_default());
                    if kind != "Document" || el.CachedIsPassword().is_ok_and(|p| p.as_bool()) {
                        continue;
                    }
                    has_document = true;
                    if Instant::now() > until {
                        return Some(best.unwrap_or_default());
                    }
                    el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                        .and_then(|p| p.DocumentRange())
                        .and_then(|range| Ok((range.GetText(size.0)?, range)))
                };
                // The page is the longest text. Frames and panels are shorter.
                if let Ok((text, range)) = text.map(|(t, range)| (t.to_string(), range)) {
                    if best.as_ref().is_none_or(|b| text.len() > b.len()) {
                        best = Some(text);
                        range_of_best = Some(range);
                    }
                }
            }
            let is_cut = |t: &String| t.encode_utf16().count() >= size.0.max(0) as usize;
            if let (Some(text), Some(range)) = (&mut best, range_of_best) {
                if size.1 > 0 && is_cut(text) && Instant::now() < until {
                    // SAFETY: as above.
                    if let Ok(end) = unsafe { Self::end_of(&range, size.1) } {
                        text.push_str("\n(...)\n");
                        text.push_str(&end);
                    }
                }
            }
            best.or_else(|| (!has_document).then(String::new))
        }

        unsafe fn end_of(
            range: &windows::Win32::UI::Accessibility::IUIAutomationTextRange,
            count: i32,
        ) -> windows::core::Result<String> {
            use windows::Win32::UI::Accessibility::{
                TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
            };
            let start = TextPatternRangeEndpoint_Start;
            let end = range.Clone()?;
            end.MoveEndpointByRange(start, range, TextPatternRangeEndpoint_End)?;
            end.MoveEndpointByUnit(start, TextUnit_Character, -count)?;
            Ok(end.GetText(count)?.to_string())
        }

        pub fn text(&mut self, hwnd: isize, size: (i32, i32)) -> Result<String, UiaError> {
            let of_table = self
                .last
                .as_ref()
                .filter(|w| w.hwnd == hwnd && w.is_new && w.used.elapsed() < TEXT_AFTER_TABLE);
            if let Some(walk) = of_table {
                self.limit(Some(TEXT_READ));
                let text = Self::longest_text(&walk.elements, size);
                self.limit(None);
                if let Some(text) = text {
                    return Ok(text);
                }
            }
            // The documents of the last walk are gone, so find the new ones.
            let (elements, _) = self.walk_within(hwnd, Some(TEXT_WALK))?;
            self.limit(Some(TEXT_READ));
            let text = Self::longest_text(&elements, size);
            self.limit(None);
            Ok(text.unwrap_or_default())
        }

        pub fn password_rects(
            &self,
            hwnds: &[isize],
            mask_labeled_secrets: bool,
        ) -> Result<Vec<bluemoon_core::types::Rect>, UiaError> {
            let mut rects = Vec::new();
            for &hwnd in hwnds {
                let hwnd_handle = HWND(hwnd as *mut core::ffi::c_void);
                // SAFETY: lightweight cache request on dedicated COM thread.
                let root = unsafe {
                    self.uia
                        .ElementFromHandleBuildCache(hwnd_handle, &self.password_cache)
                        .map_err(com_err)?
                };
                // SAFETY: uncapped FindAllBuildCache with lightweight 4-property cache.
                let array: IUIAutomationElementArray = unsafe {
                    root.FindAllBuildCache(
                        TreeScope_Subtree,
                        &self.password_condition,
                        &self.password_cache,
                    )
                    .map_err(com_err)?
                };
                let len = unsafe { array.Length().map_err(com_err)? };
                for i in 0..len {
                    let el = unsafe { array.GetElement(i).map_err(com_err)? };
                    let offscreen = unsafe { el.CachedIsOffscreen() }
                        .map(|b| b.as_bool())
                        .unwrap_or(true);
                    let rect = unsafe { el.CachedBoundingRectangle() }
                        .map(|r| {
                            bluemoon_core::types::Rect::new(
                                r.left,
                                r.top,
                                r.right - r.left,
                                r.bottom - r.top,
                            )
                        })
                        .unwrap_or_default();
                    if !offscreen && !rect.is_empty() {
                        rects.push(rect);
                    }
                }
                if mask_labeled_secrets {
                    let all: IUIAutomationElementArray = unsafe {
                        root.FindAllBuildCache(
                            TreeScope_Subtree,
                            &self.condition,
                            &self.password_cache,
                        )
                        .map_err(com_err)?
                    };
                    let alen = unsafe { all.Length().map_err(com_err)? };
                    for i in 0..alen {
                        let el = unsafe { all.GetElement(i).map_err(com_err)? };
                        let offscreen = unsafe { el.CachedIsOffscreen() }
                            .map(|b| b.as_bool())
                            .unwrap_or(true);
                        if offscreen {
                            continue;
                        }
                        let role = control_type_name(
                            unsafe { el.CachedControlType() }.unwrap_or_default(),
                        );
                        if !matches!(role.as_str(), "Edit" | "ComboBox") {
                            continue;
                        }
                        let name = unsafe { el.CachedName() }
                            .map(|b| b.to_string())
                            .unwrap_or_default();
                        if crate::tree::is_labeled_secret(&name) {
                            let rect = unsafe { el.CachedBoundingRectangle() }
                                .map(|r| {
                                    bluemoon_core::types::Rect::new(
                                        r.left,
                                        r.top,
                                        r.right - r.left,
                                        r.bottom - r.top,
                                    )
                                })
                                .unwrap_or_default();
                            if !rect.is_empty() {
                                rects.push(rect);
                            }
                        }
                    }
                }
            }
            Ok(rects)
        }

        pub fn under(&self, at: Option<(i32, i32)>) -> Result<Vec<super::Named>, UiaError> {
            /// A text lies in a button, and the button can lie in a link.
            const LEVELS: usize = 3;
            let mut found = Vec::new();
            // SAFETY: COM calls on the COM thread; each result is checked.
            unsafe {
                let first = match at {
                    Some((x, y)) => self
                        .uia
                        .ElementFromPoint(windows::Win32::Foundation::POINT { x, y }),
                    None => self.uia.GetFocusedElement(),
                };
                let walker = self.uia.ControlViewWalker().map_err(com_err)?;
                let mut next = Some(first.map_err(com_err)?);
                while let Some(el) = next.take().filter(|_| found.len() < LEVELS) {
                    found.push(super::Named {
                        role: control_type_name(el.CurrentControlType().unwrap_or_default()),
                        name: el.CurrentName().unwrap_or_default().to_string(),
                        is_password: el.CurrentIsPassword().is_ok_and(|p| p.as_bool()),
                    });
                    next = walker.GetParentElement(&el).ok();
                }
            }
            Ok(found)
        }

        pub fn focus(&self) -> Result<super::Focus, UiaError> {
            use windows::Win32::UI::Accessibility::{
                UIA_DocumentControlTypeId, UIA_EditControlTypeId,
            };
            // SAFETY: COM calls on the COM thread; each result is checked.
            let (kind, name) = unsafe {
                let el = self.uia.GetFocusedElement().map_err(com_err)?;
                (
                    el.CurrentControlType().map_err(com_err)?,
                    el.CurrentName().unwrap_or_default().to_string(),
                )
            };
            Ok(if kind == UIA_EditControlTypeId {
                if name.to_lowercase().contains("address") {
                    super::Focus::AddressBar
                } else {
                    super::Focus::TextBox
                }
            } else if kind == UIA_DocumentControlTypeId {
                super::Focus::Document
            } else {
                super::Focus::Other
            })
        }

        pub fn look(&mut self, hwnd: isize, look: &Look) -> Result<Table, UiaError> {
            let is_ready = |w: &Walk| {
                w.hwnd == hwnd && w.is_new && !w.is_cut && look.since.is_some_and(|s| w.began >= s)
            };
            self.within = look.within;
            let walk = match self.last.take().filter(is_ready) {
                Some(walk) => walk,
                None => {
                    let began = Instant::now();
                    let (elements, is_cut) = self.walk_within(hwnd, look.within)?;
                    Walk {
                        hwnd,
                        began,
                        used: began,
                        elements,
                        is_cut,
                        is_new: true,
                    }
                }
            };
            let table = Table {
                elements: self.table(&walk.elements, look),
                is_cut: walk.is_cut,
            };
            self.last = Some(Walk {
                used: Instant::now(),
                ..walk
            });
            Ok(table)
        }

        fn table(&self, els: &[IUIAutomationElement], look: &Look) -> Vec<UiaElement> {
            let max = look.max;
            // Cheap cached pass over everything the walk returned...
            let mut candidates: Vec<(usize, RawElement)> = els
                .iter()
                .enumerate()
                .map(|(i, el)| (i, self.cheap(el)))
                .filter(|(_, e)| {
                    let is_cell = e.role == "DataItem" && !e.name.trim().is_empty();
                    !e.offscreen
                        && !e.rect.is_empty()
                        && (is_cell || crate::tree::is_actionable(&e.role))
                })
                .collect();
            // Cells tell which row a button belongs to. A big sheet has too many.
            if candidates.len() > max {
                candidates.retain(|(_, e)| e.role != "DataItem");
            }
            crate::tree::drop_copies(&mut candidates, |(_, e)| e);
            crate::tree::keep_top(&mut candidates, max, look.wanted.as_ref(), |(_, e)| e);
            // ...then value (only for value-bearing controls) and cached runtime id.
            let mut raws = Vec::with_capacity(candidates.len());
            for (idx, mut raw) in candidates {
                let el = &els[idx];
                if !raw.is_password
                    && matches!(
                        raw.role.as_str(),
                        "Edit" | "ComboBox" | "Document" | "Slider" | "Spinner"
                    )
                {
                    raw.value = self.value_of(el);
                }
                if matches!(raw.role.as_str(), "CheckBox" | "RadioButton") {
                    raw.value = Self::is_on(el).map(|on| if on { "on" } else { "off" }.into());
                }
                // SAFETY: a cached property read on the COM thread.
                let selected =
                    unsafe { el.GetCachedPropertyValue(UIA_SelectionItemIsSelectedPropertyId) };
                if matches!(raw.role.as_str(), "ListItem" | "DataItem" | "TreeItem")
                    && selected.is_ok_and(|v| bool::try_from(&v).unwrap_or(false))
                {
                    raw.patterns.push("selected".into());
                }
                raw.runtime_id = self.cached_runtime_id(el);
                raws.push(raw);
            }
            crate::tree::number(raws)
        }

        /// Narrow by the cheap cached identity first, then confirm with the
        /// exact runtime id: an element that merely looks alike is refused.
        fn is_same(&self, el: &IUIAutomationElement, target: &UiaElement) -> bool {
            let c = self.cheap(el);
            c.role == target.role
                && c.name == target.name
                && c.automation_id == target.automation_id
                && c.rect == target.rect
                && self.cached_runtime_id(el) == target.runtime_id
        }

        /// The target through its handle from the last walk, when a new read of
        /// this one element says that it is still the same and visible.
        fn find_known(&self, hwnd: isize, target: &UiaElement) -> Option<IUIAutomationElement> {
            let walk = self.last.as_ref().filter(|w| w.hwnd == hwnd)?;
            let el = walk.elements.iter().find(|el| self.is_same(el, target))?;
            // SAFETY: a COM call on the COM thread.
            let now = unsafe { el.BuildUpdatedCache(&self.cache) }.ok()?;
            (self.is_same(&now, target) && !self.cheap(&now).offscreen).then_some(now)
        }

        pub fn holder(
            &self,
            hwnd: isize,
            text: &UiaElement,
        ) -> Result<Option<UiaElement>, UiaError> {
            /// A text lies in a heading, the heading in a link.
            const LEVELS: usize = 5;
            let mut inner = self.find_known(hwnd, text).ok_or(UiaError::StaleTarget)?;
            // SAFETY: COM calls on the COM thread; each result is checked.
            let walker = unsafe { self.uia.ControlViewWalker() }.map_err(com_err)?;
            for _ in 0..LEVELS {
                let outer = unsafe { walker.GetParentElementBuildCache(&inner, &self.cache) };
                let Ok(outer) = outer else { break };
                let mut raw = self.cheap(&outer);
                if crate::tree::holds_text(&raw.role) {
                    raw.runtime_id = self.cached_runtime_id(&outer);
                    let mut found = crate::tree::number(vec![raw]);
                    return Ok(found.pop().map(|e| UiaElement { id: text.id, ..e }));
                }
                if ["Document", "Window"].contains(&raw.role.as_str()) {
                    break;
                }
                inner = outer;
            }
            Ok(None)
        }

        pub fn act(
            &mut self,
            hwnd: isize,
            target: &UiaElement,
            action: UiaAction,
            value: Option<&str>,
        ) -> Result<(), UiaError> {
            let known = self.find_known(hwnd, target);
            // From here the window can change, also when the action fails.
            if let Some(walk) = &mut self.last {
                walk.is_new = false;
            }
            let target_el = match known {
                Some(el) => el,
                None => {
                    let (els, _) = self.walk_within(hwnd, self.within)?;
                    let found = els.into_iter().find(|el| self.is_same(el, target));
                    found.ok_or(UiaError::StaleTarget)?
                }
            };
            // Patterns are only probed for this one element, at act time.
            let mut el = target.clone();
            el.patterns = self.patterns_of(&target_el);
            match plan_act(&el, action) {
                ActPlan::Invoke => unsafe {
                    target_el
                        .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                        .map_err(com_err)?
                        .Invoke()
                        .map_err(com_err)
                },
                ActPlan::Toggle => unsafe {
                    target_el
                        .GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
                        .map_err(com_err)?
                        .Toggle()
                        .map_err(com_err)
                },
                ActPlan::Select => unsafe {
                    target_el
                        .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                            UIA_SelectionItemPatternId,
                        )
                        .map_err(com_err)?
                        .Select()
                        .map_err(com_err)
                },
                ActPlan::AddSelect => unsafe {
                    target_el
                        .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(
                            UIA_SelectionItemPatternId,
                        )
                        .map_err(com_err)?
                        .AddToSelection()
                        .map_err(com_err)
                },
                ActPlan::Expand => unsafe {
                    target_el
                        .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(
                            UIA_ExpandCollapsePatternId,
                        )
                        .map_err(com_err)?
                        .Expand()
                        .map_err(com_err)
                },
                ActPlan::SetValue => {
                    let text =
                        value.ok_or_else(|| UiaError::Unsupported("no value given".into()))?;
                    unsafe {
                        target_el
                            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                            .map_err(com_err)?
                            .SetValue(&BSTR::from(text))
                            .map_err(com_err)
                    }
                }
                ActPlan::Focus => unsafe { target_el.SetFocus().map_err(com_err) },
                ActPlan::Impossible { reason } => Err(UiaError::Unsupported(reason.to_string())),
            }
        }
    }

    /// Read a runtime id SAFEARRAY of longs into a Vec without freeing the array
    /// (used when a VARIANT owns the SAFEARRAY).
    unsafe fn runtime_id_from_safearray_ref(sa: *mut SAFEARRAY) -> Vec<i32> {
        if sa.is_null() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut pv: *mut core::ffi::c_void = std::ptr::null_mut();
        if SafeArrayAccessData(sa, &mut pv).is_ok() {
            let lb = SafeArrayGetLBound(sa, 1).unwrap_or(0);
            let ub = SafeArrayGetUBound(sa, 1).unwrap_or(-1);
            let data = pv as *const i32;
            for i in lb..=ub {
                out.push(*data.offset((i - lb) as isize));
            }
            let _ = SafeArrayUnaccessData(sa);
        }
        out
    }

    /// Read a runtime id SAFEARRAY of longs into a Vec and free the array.
    unsafe fn runtime_id_vec(sa: *mut SAFEARRAY) -> Vec<i32> {
        let out = runtime_id_from_safearray_ref(sa);
        if !sa.is_null() {
            let _ = SafeArrayDestroy(sa);
        }
        out
    }

    fn control_type_name(ct: windows::Win32::UI::Accessibility::UIA_CONTROLTYPE_ID) -> String {
        use windows::Win32::UI::Accessibility::*;
        let name = if ct == UIA_ButtonControlTypeId {
            "Button"
        } else if ct == UIA_EditControlTypeId {
            "Edit"
        } else if ct == UIA_ComboBoxControlTypeId {
            "ComboBox"
        } else if ct == UIA_MenuItemControlTypeId {
            "MenuItem"
        } else if ct == UIA_TabItemControlTypeId {
            "TabItem"
        } else if ct == UIA_CheckBoxControlTypeId {
            "CheckBox"
        } else if ct == UIA_HyperlinkControlTypeId {
            "Hyperlink"
        } else if ct == UIA_ListItemControlTypeId {
            "ListItem"
        } else if ct == UIA_TreeItemControlTypeId {
            "TreeItem"
        } else if ct == UIA_DocumentControlTypeId {
            "Document"
        } else if ct == UIA_RadioButtonControlTypeId {
            "RadioButton"
        } else if ct == UIA_SliderControlTypeId {
            "Slider"
        } else if ct == UIA_SpinnerControlTypeId {
            "Spinner"
        } else if ct == UIA_SplitButtonControlTypeId {
            "SplitButton"
        } else if ct == UIA_WindowControlTypeId {
            "Window"
        } else if ct == UIA_PaneControlTypeId {
            "Pane"
        } else if ct == UIA_TextControlTypeId {
            "Text"
        } else if ct == UIA_MenuControlTypeId {
            "Menu"
        } else if ct == UIA_MenuBarControlTypeId {
            "MenuBar"
        } else if ct == UIA_ToolTipControlTypeId {
            "ToolTip"
        } else if ct == UIA_ScrollBarControlTypeId {
            "ScrollBar"
        } else if ct == UIA_GroupControlTypeId {
            "Group"
        } else {
            return format!("Control{}", ct.0);
        };
        name.to_string()
    }
}

#[cfg(test)]
mod tests {
    /// What the agent sees of a window, and how long the look takes:
    /// `BM_TITLE=YouTube cargo test -p bluemoon-uia -- --ignored --nocapture seen_live`.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs an open window"]
    fn seen_live() {
        let title = std::env::var("BM_TITLE").unwrap();
        let front = bluemoon_core::winlist::list_windows()
            .into_iter()
            .find(|w| w.title.contains(&title))
            .expect("the window");
        let engine = super::UiaEngine::spawn().unwrap();
        for seconds in [3, 3, 30] {
            let look = super::Look {
                max: 2000,
                within: Some(Duration::from_secs(seconds)),
                ..Default::default()
            };
            let began = Instant::now();
            let wait = Duration::from_secs(60);
            let table = engine.look_within(front.hwnd, look, wait).unwrap();
            println!(
                "{} ms, {} controls, cut: {}",
                began.elapsed().as_millis(),
                table.elements.len(),
                table.is_cut
            );
            if seconds == 30 {
                for e in &table.elements {
                    println!("  {} {:?} {:?}", e.role, e.rect, e.name);
                }
            }
        }
    }

    #[test]
    fn a_request_that_nobody_waits_for_does_not_run() {
        let (tx, rx) = crossbeam_channel::unbounded();
        tx.send((Instant::now() - Duration::from_secs(1), "late"))
            .unwrap();
        tx.send((Instant::now() + Duration::from_secs(60), "wanted"))
            .unwrap();
        drop(tx);
        assert_eq!(super::next_live(&rx), Some("wanted"));
        assert_eq!(super::next_live(&rx), None);
    }

    use super::*;

    #[test]
    fn engine_spawn_reports_a_clear_error_off_windows_or_a_working_thread() {
        // On Windows this starts the real COM thread; elsewhere it must fail
        // with a clear message, never panic.
        match UiaEngine::spawn() {
            Ok(engine) => {
                // Acting on an invalid window must error, not hang or crash.
                let r = engine.tree(0, 10);
                assert!(r.is_err());
            }
            Err(e) => assert!(matches!(e, UiaError::Com(_) | UiaError::NoAnswer)),
        }
    }
}
