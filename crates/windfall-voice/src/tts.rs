//! Offline spoken replies through Windows SAPI - no API key, no network.
//!
//! The COM voice object is created, used and dropped on one dedicated
//! thread (COM objects are thread-affine); callers just send text. Off by
//! default: spoken replies are opt-in.

/// Anything that can speak a short reply.
pub trait Speaker: Send {
    /// Queue `text` for speaking; returns immediately.
    fn speak(&self, text: &str) -> Result<(), String>;
    /// Cut off whatever is being said.
    fn stop(&self);
}

/// Records what it was asked to say (tests, dry runs).
#[derive(Debug, Default)]
pub struct MockSpeaker {
    pub said: std::sync::Mutex<Vec<String>>,
}

impl Speaker for MockSpeaker {
    fn speak(&self, text: &str) -> Result<(), String> {
        self.said.lock().map_err(|e| e.to_string())?.push(text.to_string());
        Ok(())
    }

    fn stop(&self) {}
}

enum TtsCmd {
    Speak(String),
    /// Speak and reply when the voice is done.
    SpeakAndWait(String, crossbeam_channel::Sender<Result<(), String>>),
    Stop,
    Quit,
}

/// The Windows SAPI speaker.
pub struct WindowsTts {
    tx: crossbeam_channel::Sender<TtsCmd>,
    join: parking_lot::Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl WindowsTts {
    /// Start the speech thread. Fails only if the thread cannot start; a
    /// machine without a voice reports the error on the first `speak`.
    pub fn start() -> Result<Self, String> {
        let (tx, rx) = crossbeam_channel::bounded::<TtsCmd>(16);
        let join = std::thread::Builder::new()
            .name("windfall-tts".into())
            .spawn(move || speech_thread(rx))
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, join: parking_lot::Mutex::new(Some(join)) })
    }
}

impl WindowsTts {
    /// Speak `text` and return only when the voice has finished it. Used by
    /// the CLI (`run --speak`, `say`) where the process should not exit
    /// mid-sentence.
    pub fn speak_blocking(&self, text: &str) -> Result<(), String> {
        let (tx, rx) = crossbeam_channel::bounded(1);
        self.tx
            .send(TtsCmd::SpeakAndWait(text.to_string(), tx))
            .map_err(|_| "the speech thread is gone".to_string())?;
        rx.recv_timeout(std::time::Duration::from_secs(120))
            .map_err(|_| "the speech thread did not answer".to_string())?
    }
}

impl Speaker for WindowsTts {
    fn speak(&self, text: &str) -> Result<(), String> {
        self.tx
            .send(TtsCmd::Speak(text.to_string()))
            .map_err(|_| "the speech thread is gone".to_string())
    }

    fn stop(&self) {
        let _ = self.tx.send(TtsCmd::Stop);
    }
}

impl Drop for WindowsTts {
    fn drop(&mut self) {
        let _ = self.tx.send(TtsCmd::Quit);
        if let Some(j) = self.join.lock().take() {
            let _ = j.join();
        }
    }
}

fn speech_thread(rx: crossbeam_channel::Receiver<TtsCmd>) {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Media::Speech::{ISpVoice, SpVoice, SPF_ASYNC, SPF_PURGEBEFORESPEAK};
        use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_MULTITHREADED};
        // SAFETY: COM on this dedicated thread, balanced below.
        let inited = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        let voice: Option<ISpVoice> = unsafe { CoCreateInstance(&SpVoice, None, CLSCTX_ALL).ok() };
        for cmd in rx {
            match cmd {
                TtsCmd::Speak(text) => {
                    if let Some(v) = &voice {
                        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
                        // SAFETY: the string outlives the call; async flags queue it.
                        let _ = unsafe {
                            v.Speak(PCWSTR(wide.as_ptr()), (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32, None)
                        };
                    }
                }
                TtsCmd::SpeakAndWait(text, reply) => {
                    let outcome = match &voice {
                        Some(v) => {
                            let wide: Vec<u16> =
                                text.encode_utf16().chain(std::iter::once(0)).collect();
                            // SAFETY: the string outlives both calls; the wait
                            // blocks this thread until the sentence is done.
                            let said = unsafe {
                                v.Speak(
                                    PCWSTR(wide.as_ptr()),
                                    (SPF_ASYNC.0 | SPF_PURGEBEFORESPEAK.0) as u32,
                                    None,
                                )
                            };
                            match said {
                                Ok(()) => {
                                    let waited = unsafe { v.WaitUntilDone(u32::MAX) };
                                    waited.map_err(|e| e.to_string())
                                }
                                Err(e) => Err(e.to_string()),
                            }
                        }
                        None => Err("no speech voice is installed".to_string()),
                    };
                    let _ = reply.send(outcome);
                }
                TtsCmd::Stop => {
                    if let Some(v) = &voice {
                        // SAFETY: an empty speak with purge stops the queue.
                        let _ = unsafe { v.Speak(PCWSTR::null(), SPF_PURGEBEFORESPEAK.0 as u32, None) };
                    }
                }
                TtsCmd::Quit => break,
            }
        }
        drop(voice);
        if inited {
            // SAFETY: balances the CoInitializeEx above.
            unsafe { CoUninitialize() };
        }
    }
    #[cfg(not(windows))]
    {
        for _ in rx {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_speaker_records() {
        let s = MockSpeaker::default();
        s.speak("hello").unwrap();
        s.speak("world").unwrap();
        assert_eq!(*s.said.lock().unwrap(), vec!["hello".to_string(), "world".to_string()]);
    }

    #[cfg(windows)]
    #[test]
    fn blocking_speak_returns_when_done_or_with_no_voice() {
        let tts = WindowsTts::start().expect("speech thread");
        // On a machine with a voice this returns Ok(()) once the sentence is
        // spoken; on one without it returns Err("no speech voice is installed").
        // Either way it must return, never hang or panic.
        let outcome = tts.speak_blocking("Windfall.");
        match outcome {
            Ok(()) => {}
            Err(e) => assert!(e.contains("no speech voice"), "unexpected error: {e}"),
        }
    }

    #[cfg(windows)]
    #[test]
    fn sapi_thread_starts_and_accepts_text() {
        let tts = WindowsTts::start().expect("speech thread");
        // Whether a voice is installed varies by machine; the call must never
        // panic and the thread must shut down cleanly either way.
        let _ = tts.speak("Windfall test.");
        tts.stop();
        drop(tts);
    }
}
