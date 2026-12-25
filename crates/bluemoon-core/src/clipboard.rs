//! Reading and writing the text clipboard.
//!
//! The backend is a trait so the agent logic can be tested without touching
//! the real clipboard (which is global machine state): [`SystemClipboard`] is
//! the Windows implementation, [`MemoryClipboard`] is the test double.

/// Anything that can read and write plain text on the clipboard.
pub trait ClipboardBackend: Send + Sync {
    /// The current text, or an error when the clipboard holds no text.
    fn get_text(&self) -> Result<String, String>;
    /// Replace the clipboard with `text`.
    fn set_text(&self, text: &str) -> Result<(), String>;
}

/// The real Windows clipboard.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClipboard;

#[cfg(windows)]
impl ClipboardBackend for SystemClipboard {
    fn get_text(&self) -> Result<String, String> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::DataExchange::{GetClipboardData, IsClipboardFormatAvailable};
        use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
        use windows::Win32::System::Ole::CF_UNICODETEXT;

        let _guard = open_retrying()?;
        // SAFETY: the clipboard is open on this thread (guarded above) and the
        // handle stays valid until it closes.
        unsafe {
            if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
                return Err("the clipboard holds no text".into());
            }
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32)
                .map_err(|e| format!("cannot read the clipboard: {e}"))?;
            let h = HGLOBAL(handle.0);
            let ptr = GlobalLock(h) as *const u16;
            if ptr.is_null() {
                return Err("cannot lock the clipboard data".into());
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 {
                len += 1;
            }
            let text = String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len));
            let _ = GlobalUnlock(h);
            Ok(text)
        }
    }

    fn set_text(&self, text: &str) -> Result<(), String> {
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
        use windows::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };
        use windows::Win32::System::Ole::CF_UNICODETEXT;

        let _guard = open_retrying()?;
        // SAFETY: the clipboard is open on this thread; the allocated block is
        // handed to the system on success and freed on failure.
        unsafe {
            EmptyClipboard().map_err(|e| format!("cannot empty the clipboard: {e}"))?;
            let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes = wide.len() * std::mem::size_of::<u16>();
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes)
                .map_err(|e| format!("cannot allocate clipboard memory: {e}"))?;
            let ptr = GlobalLock(h) as *mut u16;
            if ptr.is_null() {
                let _ = windows::Win32::Foundation::GlobalFree(h);
                return Err("cannot lock clipboard memory".into());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(h);
            if let Err(e) = SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(h.0)) {
                let _ = windows::Win32::Foundation::GlobalFree(h);
                return Err(format!("cannot set the clipboard: {e}"));
            }
            Ok(())
        }
    }
}

#[cfg(not(windows))]
impl ClipboardBackend for SystemClipboard {
    fn get_text(&self) -> Result<String, String> {
        Err("the system clipboard is Windows-only".into())
    }

    fn set_text(&self, _text: &str) -> Result<(), String> {
        Err("the system clipboard is Windows-only".into())
    }
}

/// Everything on the clipboard, so that it can be put back.
#[cfg(windows)]
pub struct Saved(Vec<(u32, Vec<u8>)>);

/// Rises with each change of the clipboard.
#[cfg(windows)]
pub fn change_count() -> u32 {
    // SAFETY: a plain question to Windows.
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

/// Copy all of the clipboard: text, pictures and lists of files. An error when
/// it could not be put back as it was, or when its owner marked it as secret.
#[cfg(windows)]
pub fn save() -> Result<Saved, String> {
    use windows::Win32::Foundation::HGLOBAL;
    use windows::Win32::System::DataExchange::{
        EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    };
    use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
    /// Password managers put one of these next to a password.
    const SECRET: &[&str] = &[
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
    ];
    /// They hold pointers of the program that copied.
    const OWN: &[&str] = &["DataObject", "Ole Private Data"];
    const MOST: usize = 64 << 20;

    let _guard = open_retrying()?;
    let (mut all, mut size, mut has_more) = (Vec::new(), 0, false);
    let mut format = 0;
    loop {
        // SAFETY: the clipboard is open on this thread, and each handle is
        // valid until it closes. A block is read in its own size only.
        unsafe {
            format = EnumClipboardFormats(format);
            if format == 0 {
                break;
            }
            let mut name = [0u16; 128];
            let len = GetClipboardFormatNameW(format, &mut name).max(0) as usize;
            let name = String::from_utf16_lossy(&name[..len]);
            if SECRET.contains(&name.as_str()) {
                return Err("the clipboard holds a secret".into());
            }
            // These are handles of drawings. Windows makes them again from the
            // picture data next to them.
            let is_block = !matches!(format, 2 | 3 | 9 | 14 | 0x80..=0x8E | 0x200..=0x3FF);
            if !is_block || OWN.contains(&name.as_str()) {
                has_more = true;
                continue;
            }
            let Ok(handle) = GetClipboardData(format) else {
                has_more = true;
                continue;
            };
            let block = HGLOBAL(handle.0);
            let bytes = GlobalSize(block);
            size += bytes;
            if size > MOST {
                return Err("the clipboard holds too much".into());
            }
            let start = GlobalLock(block) as *const u8;
            if start.is_null() || bytes == 0 {
                has_more = true;
                continue;
            }
            all.push((format, std::slice::from_raw_parts(start, bytes).to_vec()));
            let _ = GlobalUnlock(block);
        }
    }
    if all.is_empty() && has_more {
        return Err("the clipboard holds something that cannot be put back".into());
    }
    Ok(Saved(all))
}

#[cfg(windows)]
impl Saved {
    /// Put all of it back. The clipboard is empty when it was empty before.
    pub fn put_back(&self) -> Result<(), String> {
        use windows::Win32::Foundation::{GlobalFree, HANDLE};
        use windows::Win32::System::DataExchange::{EmptyClipboard, SetClipboardData};
        use windows::Win32::System::Memory::{
            GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
        };
        let _guard = open_retrying()?;
        // SAFETY: as in `set_text`: a block belongs to Windows after a success,
        // and is freed here after a failure.
        unsafe {
            EmptyClipboard().map_err(|e| format!("cannot empty the clipboard: {e}"))?;
            for (format, bytes) in &self.0 {
                let block = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
                let start = GlobalLock(block) as *mut u8;
                if start.is_null() {
                    let _ = GlobalFree(block);
                    return Err("cannot lock clipboard memory".into());
                }
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), start, bytes.len());
                let _ = GlobalUnlock(block);
                if let Err(e) = SetClipboardData(*format, HANDLE(block.0)) {
                    let _ = GlobalFree(block);
                    return Err(format!("cannot set the clipboard: {e}"));
                }
            }
        }
        Ok(())
    }
}

/// Open the clipboard, retrying while another app holds it.
#[cfg(windows)]
fn open_retrying() -> Result<ClipboardGuard, String> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::DataExchange::OpenClipboard;

    let mut last = String::new();
    for _ in 0..8 {
        // SAFETY: no window owner is required for a private open.
        match unsafe { OpenClipboard(HWND(std::ptr::null_mut())) } {
            Ok(()) => return Ok(ClipboardGuard),
            Err(e) => {
                last = e.message();
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
        }
    }
    Err(format!("the clipboard is busy: {last}"))
}

/// Closes the clipboard when dropped.
#[cfg(windows)]
struct ClipboardGuard;

#[cfg(windows)]
impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: balanced with the successful OpenClipboard.
        let _ = unsafe { windows::Win32::System::DataExchange::CloseClipboard() };
    }
}

/// Test double: keeps text in memory instead of the machine clipboard.
#[derive(Default)]
pub struct MemoryClipboard {
    text: parking_lot::Mutex<Option<String>>,
}

impl MemoryClipboard {
    pub fn with_text(text: &str) -> Self {
        Self {
            text: parking_lot::Mutex::new(Some(text.to_string())),
        }
    }

    pub fn text(&self) -> Option<String> {
        self.text.lock().clone()
    }
}

impl ClipboardBackend for MemoryClipboard {
    fn get_text(&self) -> Result<String, String> {
        self.text
            .lock()
            .clone()
            .ok_or_else(|| "the clipboard holds no text".to_string())
    }

    fn set_text(&self, text: &str) -> Result<(), String> {
        *self.text.lock() = Some(text.to_string());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_clipboard_round_trips() {
        let c = MemoryClipboard::default();
        assert!(c.get_text().is_err());
        c.set_text("hello").unwrap();
        assert_eq!(c.get_text().unwrap(), "hello");
        assert_eq!(c.text().as_deref(), Some("hello"));
        c.set_text("replaced").unwrap();
        assert_eq!(c.get_text().unwrap(), "replaced");
    }

    #[test]
    fn memory_clipboard_starts_with_text() {
        let c = MemoryClipboard::with_text("ready");
        assert_eq!(c.get_text().unwrap(), "ready");
    }

    #[test]
    fn system_clipboard_compiles_and_is_constructible() {
        let _ = SystemClipboard;
    }

    /// Touches the real machine clipboard (and restores the saved text when it
    /// can). Run explicitly: `cargo test -p bluemoon-core --lib -- --ignored`.
    #[cfg(windows)]
    #[test]
    #[ignore = "touches the real Windows clipboard; run explicitly"]
    fn system_clipboard_round_trips() {
        let c = SystemClipboard;
        let saved = c.get_text().ok();
        c.set_text("bluemoon clipboard test ✓").unwrap();
        assert_eq!(c.get_text().unwrap(), "bluemoon clipboard test ✓");
        if let Some(text) = saved {
            c.set_text(&text).unwrap();
        }
    }
}
