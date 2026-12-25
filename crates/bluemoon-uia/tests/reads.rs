//! Real windows, and how often a read asks them: one walk gives the list, the
//! page text and the handle for the action. A long page must not take long.

#![cfg(windows)]

use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use bluemoon_uia::engine::{Look, UiaEngine, UiaError};
use bluemoon_uia::UiaAction;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::UI::WindowsAndMessaging::*;

const BUTTONS: i32 = 12;
/// How often a button said its name.
static ASKED: AtomicU64 = AtomicU64::new(0);
static BUTTON_PROC: AtomicIsize = AtomicIsize::new(0);

unsafe extern "system" fn main_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    DefWindowProcW(hwnd, msg, wp, lp)
}

unsafe extern "system" fn counting_button(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_GETTEXT {
        ASKED.fetch_add(1, Ordering::SeqCst);
    }
    let next: WNDPROC = std::mem::transmute(BUTTON_PROC.load(Ordering::SeqCst));
    CallWindowProcW(next, hwnd, msg, wp, lp)
}

/// The window lies behind all others and never takes the focus.
unsafe fn make_window() -> (HWND, HWND) {
    let hinst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
    let class = w!("BlueMoonReadWindow");
    let _ = RegisterClassW(&WNDCLASSW {
        lpfnWndProc: Some(main_proc),
        hInstance: hinst,
        lpszClassName: class,
        ..Default::default()
    });
    let make = |style, class: PCWSTR, name: &HSTRING, look, x, y, w, h, parent| {
        CreateWindowExW(
            style,
            class,
            name,
            look,
            x,
            y,
            w,
            h,
            parent,
            HMENU::default(),
            hinst,
            None,
        )
        .unwrap()
    };
    let main = make(
        WS_EX_NOACTIVATE,
        class,
        &"Blue Moon read fixture".into(),
        WS_OVERLAPPEDWINDOW,
        100,
        100,
        700,
        560,
        HWND::default(),
    );
    let mut first = HWND::default();
    for i in 0..BUTTONS {
        let button = make(
            WINDOW_EX_STYLE(0),
            w!("BUTTON"),
            &format!("Button {i}").into(),
            WS_CHILD | WS_VISIBLE,
            10 + (i % 5) * 130,
            10 + (i / 5) * 50,
            120,
            40,
            main,
        );
        let old = SetWindowLongPtrW(button, GWLP_WNDPROC, counting_button as *const () as isize);
        BUTTON_PROC.store(old, Ordering::SeqCst);
        if i == 0 {
            first = button;
        }
    }
    // This editor is a document with text for UI Automation.
    let _ = LoadLibraryW(w!("Msftedit.dll"));
    make(
        WINDOW_EX_STYLE(0),
        w!("RICHEDIT50W"),
        &"The words of the page".into(),
        WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_MULTILINE as u32),
        10,
        420,
        600,
        40,
        main,
    );
    for (i, (name, kind, is_on)) in [
        ("Box on", BS_AUTOCHECKBOX, 1),
        ("Box off", BS_AUTOCHECKBOX, 0),
        ("Radio on", BS_AUTORADIOBUTTON, 1),
        ("Radio off", BS_AUTORADIOBUTTON, 0),
    ]
    .into_iter()
    .enumerate()
    {
        let look = WS_CHILD | WS_VISIBLE | WINDOW_STYLE(kind as u32);
        let at = 10 + i as i32 * 130;
        let none = WINDOW_EX_STYLE(0);
        let button = make(
            none,
            w!("BUTTON"),
            &name.into(),
            look,
            at,
            470,
            120,
            20,
            main,
        );
        SendMessageW(button, BM_SETCHECK, WPARAM(is_on), LPARAM(0));
    }
    show_behind(main);
    (main, first)
}

unsafe fn show_behind(main: HWND) {
    let _ = ShowWindow(main, SW_SHOWNOACTIVATE);
    let quiet = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
    let _ = SetWindowPos(main, HWND_BOTTOM, 0, 0, 0, 0, quiet);
}

fn pump_until(done: impl Fn() -> bool) {
    let mut msg = MSG::default();
    while !done() {
        // SAFETY: a standard message pump.
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn within(ms: u64) -> Look {
    Look {
        max: 150,
        within: Some(Duration::from_millis(ms)),
        ..Look::default()
    }
}

#[test]
fn one_walk_gives_the_list_the_text_and_the_handle() {
    bluemoon_core::coord::init_dpi_awareness();
    // SAFETY: standard window setup on this thread.
    let (main, first) = unsafe { make_window() };
    let started = Instant::now();
    pump_until(|| started.elapsed() > Duration::from_millis(300));
    let (hwnd, button) = (main.0 as isize, first.0 as isize);

    let worker = std::thread::spawn(move || {
        let engine = UiaEngine::shared().expect("UIA engine on Windows");

        // The read that began while the person spoke answers the task.
        let since = Instant::now();
        engine.read_ahead(hwnd, Duration::from_secs(3));
        let ready = |since| Look {
            since: Some(since),
            ..within(3000)
        };
        let all = engine.look(hwnd, ready(since)).expect("the kept read");
        assert!(!all.is_cut);
        let named = |t: &bluemoon_uia::engine::Table| {
            let buttons = t.elements.iter().filter(|e| e.name.starts_with("Button "));
            buttons.count()
        };
        assert_eq!(named(&all), BUTTONS as usize);
        for (name, state) in [
            ("Box on", "on"),
            ("Box off", "off"),
            ("Radio on", "on"),
            ("Radio off", "off"),
        ] {
            let found = all.elements.iter().find(|e| e.name == name).expect(name);
            assert_eq!(found.value.as_deref(), Some(state), "{name}");
        }
        let asked = ASKED.load(Ordering::SeqCst);
        assert_eq!(
            engine.look(hwnd, ready(since)).unwrap().elements,
            all.elements
        );
        assert_eq!(ASKED.load(Ordering::SeqCst), asked, "it read again");

        assert!(engine
            .text(hwnd, 100)
            .is_ok_and(|t| t.starts_with("The words of the page")));
        let cut = engine.text_with_end(hwnd, 9, 4).unwrap();
        assert!(
            cut.starts_with("The words") && cut.contains("(...)"),
            "{cut}"
        );
        assert!(cut.trim_end().ends_with("page"), "{cut}");
        assert_eq!(ASKED.load(Ordering::SeqCst), asked, "the text read again");

        // An action uses the handle of the list, and checks it first.
        let of_list = all.elements.iter().find(|e| e.name == "Button 0").unwrap();
        engine
            .act(hwnd, of_list, UiaAction::Press, None)
            .expect("press");
        let extra = ASKED.load(Ordering::SeqCst) - asked;
        assert!(extra < BUTTONS as u64, "it read all {extra} names again");
        // After an action the old read is not taken for a new one.
        engine.look(hwnd, ready(since)).unwrap();
        assert!(ASKED.load(Ordering::SeqCst) >= asked + BUTTONS as u64);

        // SAFETY: only a message to our own window, which its thread handles.
        unsafe { SendMessageW(HWND(button as *mut _), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        let gone = engine.act(hwnd, of_list, UiaAction::Press, None);
        assert_eq!(gone, Err(UiaError::StaleTarget));
    });
    pump_until(|| worker.is_finished());
    // SAFETY: our own window.
    unsafe {
        let _ = DestroyWindow(main);
    }
    worker.join().expect("UIA worker");
}

/// A long page as a browser gives it: one window, many elements, and each
/// question about one of them takes a moment.
#[allow(non_upper_case_globals)] // The names are those of Windows.
mod page {
    use super::*;
    use windows::core::{implement, Error, Result, VARIANT};
    use windows::Win32::System::Com::SAFEARRAY;
    use windows::Win32::System::Ole::{SafeArrayCreateVector, SafeArrayPutElement};
    use windows::Win32::System::Variant::VT_I4;
    use windows::Win32::UI::Accessibility::*;

    /// Groups on the screen, groups below it, and the items in each.
    pub static SHAPE: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    const QUESTION: Duration = Duration::from_micros(100);
    /// 1: each item has a text in it.
    pub static HAS_TEXT: AtomicU64 = AtomicU64::new(0);
    pub static PRESSES: AtomicU64 = AtomicU64::new(0);

    fn shape(i: usize) -> u64 {
        SHAPE[i].load(Ordering::SeqCst)
    }

    #[derive(Clone, Copy, PartialEq)]
    enum At {
        Root,
        Group(u64),
        Item(u64, u64),
        Text(u64, u64),
    }

    #[implement(
        IRawElementProviderSimple,
        IRawElementProviderFragment,
        IRawElementProviderFragmentRoot,
        IInvokeProvider
    )]
    pub struct Node {
        hwnd: isize,
        at: At,
    }

    impl Node {
        pub fn root(hwnd: HWND) -> IRawElementProviderSimple {
            Self {
                hwnd: hwnd.0 as isize,
                at: At::Root,
            }
            .into()
        }

        fn place(&self) -> (f64, f64) {
            match self.at {
                At::Root => (0.0, 0.0),
                At::Group(g) => (0.0, g as f64 * 20.0),
                At::Item(g, i) | At::Text(g, i) => (i as f64 * 20.0, g as f64 * 20.0),
            }
        }
    }

    fn array(ids: &[i32]) -> *mut SAFEARRAY {
        // SAFETY: a new array of `ids.len()` numbers, filled in its limits.
        unsafe {
            let array = SafeArrayCreateVector(VT_I4, 0, ids.len() as u32);
            for (i, id) in ids.iter().enumerate() {
                let _ = SafeArrayPutElement(array, &(i as i32), (id as *const i32).cast());
            }
            array
        }
    }

    impl IInvokeProvider_Impl for Node_Impl {
        fn Invoke(&self) -> Result<()> {
            PRESSES.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
    }

    impl IRawElementProviderSimple_Impl for Node_Impl {
        fn ProviderOptions(&self) -> Result<ProviderOptions> {
            Ok(ProviderOptions_ServerSideProvider | ProviderOptions_UseComThreading)
        }
        fn GetPatternProvider(&self, kind: UIA_PATTERN_ID) -> Result<windows::core::IUnknown> {
            if !matches!(self.at, At::Item(..)) || kind != UIA_InvokePatternId {
                return Err(Error::empty());
            }
            let press: IInvokeProvider = Node {
                hwnd: self.hwnd,
                at: self.at,
            }
            .into();
            Ok(press.into())
        }
        fn GetPropertyValue(&self, property: UIA_PROPERTY_ID) -> Result<VARIANT> {
            let began = Instant::now();
            while began.elapsed() < QUESTION {
                std::hint::spin_loop();
            }
            let group = match self.at {
                At::Root => return Err(Error::empty()),
                At::Group(g) | At::Item(g, _) | At::Text(g, _) => g,
            };
            Ok(match property {
                UIA_NamePropertyId => match self.at {
                    At::Item(g, i) => VARIANT::from(format!("Item {g}-{i}").as_str()),
                    At::Text(g, i) => VARIANT::from(format!("Text {g}-{i}").as_str()),
                    _ => return Err(Error::empty()),
                },
                UIA_ControlTypePropertyId => VARIANT::from(match self.at {
                    At::Item(..) => UIA_ButtonControlTypeId.0,
                    At::Text(..) => UIA_TextControlTypeId.0,
                    _ => UIA_GroupControlTypeId.0,
                }),
                UIA_IsOffscreenPropertyId => VARIANT::from(group >= shape(0)),
                UIA_IsEnabledPropertyId | UIA_IsControlElementPropertyId => VARIANT::from(true),
                _ => return Err(Error::empty()),
            })
        }
        fn HostRawElementProvider(&self) -> Result<IRawElementProviderSimple> {
            if self.at != At::Root {
                return Err(Error::empty());
            }
            // SAFETY: our own live window.
            unsafe { UiaHostProviderFromHwnd(HWND(self.hwnd as *mut _)) }
        }
    }

    impl IRawElementProviderFragment_Impl for Node_Impl {
        fn Navigate(&self, way: NavigateDirection) -> Result<IRawElementProviderFragment> {
            let groups = shape(0) + shape(1);
            let items = shape(2);
            let to = match (self.at, way) {
                (At::Root, NavigateDirection_FirstChild) => At::Group(0),
                (At::Root, NavigateDirection_LastChild) => At::Group(groups - 1),
                (At::Group(_), NavigateDirection_Parent) => At::Root,
                (At::Group(g), NavigateDirection_FirstChild) => At::Item(g, 0),
                (At::Group(g), NavigateDirection_LastChild) => At::Item(g, items - 1),
                (At::Group(g), NavigateDirection_NextSibling) if g + 1 < groups => At::Group(g + 1),
                (At::Group(g), NavigateDirection_PreviousSibling) if g > 0 => At::Group(g - 1),
                (At::Item(g, _), NavigateDirection_Parent) => At::Group(g),
                (At::Text(g, i), NavigateDirection_Parent) => At::Item(g, i),
                (At::Item(g, i), NavigateDirection_FirstChild | NavigateDirection_LastChild)
                    if HAS_TEXT.load(Ordering::SeqCst) == 1 =>
                {
                    At::Text(g, i)
                }
                (At::Item(g, i), NavigateDirection_NextSibling) if i + 1 < items => {
                    At::Item(g, i + 1)
                }
                (At::Item(g, i), NavigateDirection_PreviousSibling) if i > 0 => At::Item(g, i - 1),
                _ => return Err(Error::empty()),
            };
            Ok(Node {
                hwnd: self.hwnd,
                at: to,
            }
            .into())
        }
        fn GetRuntimeId(&self) -> Result<*mut SAFEARRAY> {
            let own = UiaAppendRuntimeId as i32;
            match self.at {
                At::Root => Err(Error::empty()),
                At::Group(g) => Ok(array(&[own, g as i32])),
                At::Item(g, i) => Ok(array(&[own, g as i32, i as i32])),
                At::Text(g, i) => Ok(array(&[own, g as i32, i as i32, 1])),
            }
        }
        fn BoundingRectangle(&self) -> Result<UiaRect> {
            let (left, top) = self.place();
            Ok(UiaRect {
                left,
                top,
                width: 18.0,
                height: 18.0,
            })
        }
        fn GetEmbeddedFragmentRoots(&self) -> Result<*mut SAFEARRAY> {
            Err(Error::empty())
        }
        fn SetFocus(&self) -> Result<()> {
            Ok(())
        }
        fn FragmentRoot(&self) -> Result<IRawElementProviderFragmentRoot> {
            Ok(Node {
                hwnd: self.hwnd,
                at: At::Root,
            }
            .into())
        }
    }

    impl IRawElementProviderFragmentRoot_Impl for Node_Impl {
        fn ElementProviderFromPoint(&self, _: f64, _: f64) -> Result<IRawElementProviderFragment> {
            Err(Error::empty())
        }
        fn GetFocus(&self) -> Result<IRawElementProviderFragment> {
            Err(Error::empty())
        }
    }

    pub unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        if msg == WM_GETOBJECT && lp.0 as i32 == UiaRootObjectId {
            return UiaReturnRawElementProvider(hwnd, wp, lp, &Node::root(hwnd));
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[test]
fn a_long_page_gives_its_visible_part_in_time() {
    let set = |shape: [u64; 3]| {
        for (place, n) in page::SHAPE.iter().zip(shape) {
            place.store(n, Ordering::SeqCst);
        }
    };
    // 300 items to see, and 15,000 below.
    set([6, 300, 50]);
    // SAFETY: standard window setup on this thread.
    let main = unsafe {
        let hinst = HINSTANCE(GetModuleHandleW(None).unwrap().0);
        let class = w!("BlueMoonLongPage");
        let _ = RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(page::proc),
            hInstance: hinst,
            lpszClassName: class,
            ..Default::default()
        });
        let main = CreateWindowExW(
            WS_EX_NOACTIVATE,
            class,
            w!("Blue Moon long page"),
            WS_OVERLAPPEDWINDOW,
            100,
            100,
            300,
            200,
            HWND::default(),
            HMENU::default(),
            hinst,
            None,
        )
        .unwrap();
        show_behind(main);
        main
    };
    let hwnd = main.0 as isize;
    let worker = std::thread::spawn(move || {
        let engine = UiaEngine::spawn().expect("UIA engine on Windows");
        let read = |what: &str| {
            let asked = Instant::now();
            let table = engine.look(hwnd, within(3000)).expect("a list");
            let took = asked.elapsed();
            let items = table.elements.iter().filter(|e| e.role == "Button").count();
            println!("{what}: {items} items in {took:?}, cut {}", table.is_cut);
            (items, table.is_cut, took)
        };
        let (items, is_cut, took) = read("long page");
        assert_eq!((items, is_cut), (150, false));
        // All of it takes more than 4 s.
        assert!(took < Duration::from_millis(3000), "{took:?}");
        // Too much to see: what was found counts.
        set([306, 1, 50]);
        let (items, is_cut, took) = read("full screen");
        assert_eq!((items, is_cut), (150, true));
        assert!(took < Duration::from_millis(4000), "{took:?}");

        // A press on a text goes to the control that holds it.
        page::HAS_TEXT.store(1, Ordering::SeqCst);
        set([2, 1, 3]);
        let table = engine.look(hwnd, within(3000)).expect("a list");
        let named = |name: &str| table.elements.iter().find(|e| e.name == name).cloned();
        let text = named("Text 1-2").expect("the text");
        let holder = engine.holder(hwnd, &text).unwrap().expect("its button");
        assert_eq!((holder.role.as_str(), holder.id), ("Button", text.id));
        assert_eq!(holder.runtime_id, named("Item 1-2").unwrap().runtime_id);
        engine.act(hwnd, &holder, UiaAction::Press, None).unwrap();
        assert_eq!(page::PRESSES.load(Ordering::SeqCst), 1);
        // A button lies in no other one.
        assert_eq!(engine.holder(hwnd, &holder), Ok(None));
    });
    pump_until(|| worker.is_finished());
    // SAFETY: our own window.
    unsafe {
        let _ = DestroyWindow(main);
    }
    worker.join().expect("UIA worker");
}
