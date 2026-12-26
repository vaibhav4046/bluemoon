//! The volume that Windows gives the microphone. A low value makes a clear
//! voice too quiet to understand, and no other part of the program can see it.

/// Below this part of the full volume, speech gets lost.
pub const LOW: f32 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MicVolume {
    /// From 0 to 1.
    pub level: f32,
    pub muted: bool,
}

impl MicVolume {
    pub fn is_low(self) -> bool {
        self.muted || self.level < LOW
    }
}

#[cfg(windows)]
mod win {
    use super::MicVolume;
    use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
    use windows::Win32::Media::Audio::{
        eCapture, eConsole, eRender, EDataFlow, IMMDeviceEnumerator, MMDeviceEnumerator,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_ALL, COINIT_MULTITHREADED,
    };

    /// Runs on its own thread, so the COM mode of the caller does not matter.
    fn with<T: Send + 'static>(
        side: EDataFlow,
        job: impl FnOnce(&IAudioEndpointVolume) -> windows::core::Result<T> + Send + 'static,
    ) -> Option<T> {
        std::thread::spawn(move || {
            // SAFETY: COM starts on this new thread, and each result is checked.
            unsafe {
                CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
                let devices: IMMDeviceEnumerator =
                    CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
                let mic = devices.GetDefaultAudioEndpoint(side, eConsole).ok()?;
                let volume: IAudioEndpointVolume = mic.Activate(CLSCTX_ALL, None).ok()?;
                job(&volume).ok()
            }
        })
        .join()
        .ok()?
    }

    pub fn get() -> Option<MicVolume> {
        with(eCapture, |v| {
            // SAFETY: plain reads from a valid interface.
            unsafe {
                Ok(MicVolume {
                    level: v.GetMasterVolumeLevelScalar()?,
                    muted: v.GetMute()?.as_bool(),
                })
            }
        })
    }

    pub fn set(level: f32) -> bool {
        set_side(eCapture, level)
    }

    pub fn set_speaker(level: f32) -> bool {
        set_side(eRender, level)
    }

    fn set_side(side: EDataFlow, level: f32) -> bool {
        let level = level.clamp(0.0, 1.0);
        with(side, move |v| {
            // SAFETY: plain writes to a valid interface. No event context.
            unsafe {
                v.SetMute(false, std::ptr::null())?;
                v.SetMasterVolumeLevelScalar(level, std::ptr::null())
            }
        })
        .is_some()
    }
}

/// Set the volume of the speakers, from 0 to 1, and take them off mute.
pub fn set_speaker(level: f32) -> bool {
    #[cfg(windows)]
    {
        win::set_speaker(level)
    }
    #[cfg(not(windows))]
    {
        let _ = level;
        false
    }
}

/// The volume of the standard microphone. `None` when Windows does not say.
pub fn get() -> Option<MicVolume> {
    #[cfg(windows)]
    {
        win::get()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

/// Set the volume and end mute. Call it only after the user agreed.
pub fn set(level: f32) -> bool {
    #[cfg(windows)]
    {
        win::set(level)
    }
    #[cfg(not(windows))]
    {
        let _ = level;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_or_muted_microphone_is_low() {
        let mic = |level, muted| MicVolume { level, muted }.is_low();
        assert!(mic(0.28, false));
        assert!(mic(1.0, true));
        assert!(!mic(0.9, false));
    }

    /// Prints the real value: `cargo test -p bluemoon-voice volume_live --
    /// --ignored --nocapture`. It changes nothing.
    #[test]
    #[ignore]
    fn volume_live() {
        println!("{:?}", get());
    }
}
