//! Offline native Windows Speech Recognition (SAPI 5.4 `SpInprocRecognizer`).
//!
//! Zero Python, zero downloaded weights, zero network traffic: binds the input
//! WAV stream directly to Windows' built-in Speech API recognizer on a
//! dedicated COM MTA thread and extracts clean dictated text.

use crate::stt::{clean_transcript, SttError, SttFuture, SttProvider};
use std::path::PathBuf;

/// Check whether a Windows SAPI speech recognizer engine is installed and ready.
pub fn recognizer_available() -> Result<String, String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Media::Speech::{
            ISpObjectTokenCategory, SpObjectTokenCategory, SPCAT_RECOGNIZERS,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        };

        // SAFETY: self-contained COM MTA probe on current thread.
        let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let res = (|| -> Result<String, String> {
            let cat: ISpObjectTokenCategory = unsafe {
                CoCreateInstance(&SpObjectTokenCategory, None, CLSCTX_ALL)
                    .map_err(|e| format!("SAPI recognizer category unavailable: {e}"))?
            };
            unsafe { cat.SetId(SPCAT_RECOGNIZERS, false) }
                .map_err(|e| format!("cannot open Windows speech recognizers: {e}"))?;
            let tokens = unsafe { cat.EnumTokens(PCWSTR::null(), PCWSTR::null()) }
                .map_err(|e| format!("no Windows speech recognizers enumerated: {e}"))?;
            let mut count = 0u32;
            let _ = unsafe { tokens.GetCount(&mut count) };
            if count == 0 {
                return Err("no Windows Speech Recognition language pack installed".into());
            }
            let mut first_name = format!("{count} recognizer(s)");
            let mut tok = [None];
            let mut fetched = 0u32;
            if unsafe { tokens.Next(1, tok.as_mut_ptr(), Some(&mut fetched)) }.is_ok()
                && fetched == 1
            {
                if let Some(t) = tok[0].take() {
                    if let Ok(pw) = unsafe { t.GetStringValue(PCWSTR::null()) } {
                        if !pw.is_null() {
                            first_name = unsafe { pw.to_string() }.unwrap_or(first_name);
                            unsafe { CoTaskMemFree(Some(pw.as_ptr().cast())) };
                        }
                    }
                }
            }
            Ok(first_name)
        })();
        if inited {
            unsafe { CoUninitialize() };
        }
        res
    }
    #[cfg(not(windows))]
    {
        Err("Windows SAPI recognition requires Windows".into())
    }
}

/// Offline Windows SAPI 5.4 speech-to-text adapter (`windows:sapi` / `native`).
#[derive(Debug, Default, Clone)]
pub struct WindowsNativeStt {
    pub language: Option<String>,
}

impl WindowsNativeStt {
    pub fn new(language: Option<String>) -> Self {
        Self { language }
    }
}

struct TempFileGuard(PathBuf);
impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl SttProvider for WindowsNativeStt {
    fn name(&self) -> &str {
        "windows:sapi"
    }

    fn transcribe<'a>(&'a self, samples: &'a [i16], rate: u32) -> SttFuture<'a> {
        let resampled = if rate == 16_000 || rate == 0 {
            samples.to_vec()
        } else {
            crate::mic::resample(samples, rate, 16_000)
        };
        Box::pin(async move {
            tokio::task::spawn_blocking(move || transcribe_sapi_blocking(&resampled, 16_000))
                .await
                .map_err(|e| SttError::Transport(format!("native STT worker panicked: {e}")))?
        })
    }
}

fn transcribe_sapi_blocking(samples: &[i16], rate: u32) -> Result<String, SttError> {
    if samples.is_empty() {
        return Ok(String::new());
    }
    #[cfg(windows)]
    {
        use windows::core::{IUnknown, Interface, PCWSTR};
        use windows::Win32::Media::Speech::{
            ISpObjectTokenCategory, ISpPhrase, ISpRecoContext, ISpRecoResult, ISpRecognizer,
            ISpStream, SpInprocRecognizer, SpObjectTokenCategory, SpStream, SPCAT_RECOGNIZERS,
            SPEI_END_SR_STREAM, SPEI_RECOGNITION, SPET_LPARAM_IS_OBJECT, SPEVENT,
            SPFM_OPEN_READONLY, SPLO_STATIC, SPRST_ACTIVE_ALWAYS, SPRS_ACTIVE, SPRS_INACTIVE,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
            COINIT_MULTITHREADED,
        };

        let tmp_path =
            std::env::temp_dir().join(format!("windfall-sapi-{}.wav", uuid::Uuid::new_v4()));
        crate::wav::write_wav(&tmp_path, samples, rate)
            .map_err(|e| SttError::Transport(format!("cannot stage WAV for SAPI: {e}")))?;
        let _guard = TempFileGuard(tmp_path.clone());

        // SAFETY: dedicated worker thread COM lifetime balanced at function exit.
        let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let outcome = (|| -> Result<String, SttError> {
            let recognizer: ISpRecognizer =
                unsafe { CoCreateInstance(&SpInprocRecognizer, None, CLSCTX_ALL) }
                    .map_err(|e| SttError::Transport(format!("SpInprocRecognizer failed: {e}")))?;

            // Select default system recognizer token for SpInprocRecognizer.
            if let Ok(cat) = unsafe {
                CoCreateInstance::<_, ISpObjectTokenCategory>(
                    &SpObjectTokenCategory,
                    None,
                    CLSCTX_ALL,
                )
            } {
                if unsafe { cat.SetId(SPCAT_RECOGNIZERS, false) }.is_ok() {
                    if let Ok(tokens) = unsafe { cat.EnumTokens(PCWSTR::null(), PCWSTR::null()) } {
                        let mut tok = [None];
                        let mut got = 0u32;
                        if unsafe { tokens.Next(1, tok.as_mut_ptr(), Some(&mut got)) }.is_ok()
                            && got == 1
                        {
                            if let Some(token) = tok[0].take() {
                                let _ = unsafe { recognizer.SetRecognizer(&token) };
                            }
                        }
                    }
                }
            }

            let stream: ISpStream = unsafe { CoCreateInstance(&SpStream, None, CLSCTX_ALL) }
                .map_err(|e| SttError::Transport(format!("SpStream failed: {e}")))?;
            let path_w: Vec<u16> = tmp_path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                stream.BindToFile(PCWSTR(path_w.as_ptr()), SPFM_OPEN_READONLY, None, None, 0)
            }
            .map_err(|e| SttError::Transport(format!("SAPI BindToFile failed: {e}")))?;

            unsafe { recognizer.SetInput(&stream, true) }
                .map_err(|e| SttError::Transport(format!("SAPI SetInput failed: {e}")))?;

            let ctx: ISpRecoContext = unsafe { recognizer.CreateRecoContext() }
                .map_err(|e| SttError::Transport(format!("SAPI CreateRecoContext failed: {e}")))?;
            let mask =
                (1u64 << (SPEI_RECOGNITION.0 as u64)) | (1u64 << (SPEI_END_SR_STREAM.0 as u64));
            unsafe { ctx.SetInterest(mask, mask) }
                .map_err(|e| SttError::Transport(format!("SAPI SetInterest failed: {e}")))?;

            let grammar = unsafe { ctx.CreateGrammar(1) }
                .map_err(|e| SttError::Transport(format!("SAPI CreateGrammar failed: {e}")))?;
            unsafe { grammar.LoadDictation(PCWSTR::null(), SPLO_STATIC) }.map_err(|e| {
                SttError::Transport(format!(
                    "SAPI LoadDictation failed (install Windows Speech pack): {e}"
                ))
            })?;
            unsafe { grammar.SetDictationState(SPRS_ACTIVE) }
                .map_err(|e| SttError::Transport(format!("SAPI SetDictationState failed: {e}")))?;
            unsafe { recognizer.SetRecoState(SPRST_ACTIVE_ALWAYS) }
                .map_err(|e| SttError::Transport(format!("SAPI SetRecoState failed: {e}")))?;

            let mut parts: Vec<String> = Vec::new();
            let started = std::time::Instant::now();
            let max_wait = std::time::Duration::from_secs(15);
            'outer: while started.elapsed() < max_wait {
                let _ = unsafe { ctx.WaitForNotifyEvent(1500) };
                loop {
                    let mut ev = SPEVENT::default();
                    let mut fetched = 0u32;
                    let hr = unsafe { ctx.GetEvents(1, &mut ev, &mut fetched) };
                    if hr.is_err() || fetched == 0 {
                        break;
                    }
                    // Extract 16-bit eEventId and 6-bit elParamType from SPEVENT bitfield.
                    let event_id = ev._bitfield & 0xFFFF;
                    let lparam_type = (ev._bitfield >> 16) & 0x3F;
                    if event_id == SPEI_RECOGNITION.0 && ev.lParam.0 != 0 {
                        // SAFETY: lParam holds an ISpRecoResult interface pointer.
                        if lparam_type == SPET_LPARAM_IS_OBJECT.0 {
                            let raw_ptr = ev.lParam.0 as *mut core::ffi::c_void;
                            if let Ok(unk) = unsafe { IUnknown::from_raw_borrowed(&raw_ptr) }
                                .ok_or(())
                                .and_then(|u| u.cast::<ISpRecoResult>().map_err(|_| ()))
                            {
                                let phrase: &ISpPhrase = &unk;
                                let mut pw = windows::core::PWSTR::null();
                                if unsafe {
                                    phrase.GetText(u32::MAX, u32::MAX, true, &mut pw, None)
                                }
                                .is_ok()
                                    && !pw.is_null()
                                {
                                    if let Ok(s) = unsafe { pw.to_string() } {
                                        if !s.trim().is_empty() {
                                            parts.push(s);
                                        }
                                    }
                                    unsafe { CoTaskMemFree(Some(pw.as_ptr().cast())) };
                                }
                            }
                            let _ = unsafe { IUnknown::from_raw(raw_ptr) };
                        }
                    } else if event_id == SPEI_END_SR_STREAM.0 {
                        break 'outer;
                    }
                }
            }
            let _ = unsafe { grammar.SetDictationState(SPRS_INACTIVE) };
            let _ = unsafe { stream.Close() };
            Ok(clean_transcript(&parts.join(" ")))
        })();
        if inited {
            unsafe { CoUninitialize() };
        }
        outcome
    }
    #[cfg(not(windows))]
    {
        let _ = (samples, rate);
        Err(SttError::Transport("Windows SAPI requires Windows".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizer_probe_returns_cleanly() {
        // Must never panic or hang whether or not a speech pack is installed.
        let _ = recognizer_available();
    }

    #[tokio::test]
    async fn silence_transcribes_without_panic() {
        let stt = WindowsNativeStt::default();
        assert_eq!(stt.name(), "windows:sapi");
        let silence = vec![0i16; 8000];
        let res = stt.transcribe(&silence, 16_000).await;
        match res {
            Ok(text) => assert!(text.len() < 128),
            Err(SttError::Transport(_)) => {}
            Err(other) => panic!("unexpected SAPI error: {other:?}"),
        }
    }
}
