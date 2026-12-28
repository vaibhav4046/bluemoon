//! The parts of Windows behind the everyday orders: light, radios, power, time
//! and disk. Each function does one thing and says what went wrong.

#[cfg(windows)]
pub use win::*;

#[cfg(windows)]
mod win {
    use std::os::windows::process::CommandExt;
    use std::path::{Path, PathBuf};
    use windows::core::{w, PCWSTR};

    const NO_WINDOW: u32 = 0x0800_0000;

    /// A program of Windows by its full path, so that no other one can take its name.
    fn system32(name: &str) -> Result<PathBuf, String> {
        let root = std::env::var_os("SystemRoot").ok_or("Windows has no folder")?;
        Ok(Path::new(&root).join("System32").join(name))
    }

    fn run(program: &str, args: &[&str]) -> Result<String, String> {
        let out = std::process::Command::new(system32(program)?)
            .args(args)
            .creation_flags(NO_WINDOW)
            .output()
            .map_err(|e| format!("{program} does not start: {e}"))?;
        if !out.status.success() {
            return Err(format!("{program} did not do it"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    /// Set the light of the built-in screen, or change it by some steps.
    pub fn brightness(level: Option<u32>, change: i32) -> Result<u32, String> {
        const GET: &str =
            "(Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightness -ErrorAction Stop | Select-Object -First 1).CurrentBrightness";
        const SHELL: &str = r"WindowsPowerShell\v1.0\powershell.exe";
        let no = |_| "This screen does not let me change its brightness.".to_string();
        let now = match level {
            Some(level) => level,
            None => {
                let now = run(SHELL, &["-NoProfile", "-Command", GET]).map_err(no)?;
                let now: i32 = now.parse().map_err(|_| no(String::new()))?;
                (now + change).clamp(0, 100) as u32
            }
        };
        let set = format!(
            "Get-CimInstance -Namespace root/wmi -ClassName WmiMonitorBrightnessMethods -ErrorAction Stop | Invoke-CimMethod -MethodName WmiSetBrightness -Arguments @{{Timeout=[uint32]1; Brightness=[byte]{now}}} -ErrorAction Stop | Out-Null"
        );
        run(SHELL, &["-NoProfile", "-Command", &set]).map_err(no)?;
        Ok(now)
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Radio {
        Bluetooth,
        Wifi,
    }

    /// Turn a radio on or off.
    pub fn radio(which: Radio, is_on: bool) -> Result<(), String> {
        use windows::Devices::Radios::{Radio as Device, RadioAccessStatus, RadioKind, RadioState};
        // On its own thread, so the COM mode of the caller does not matter.
        let done = std::thread::spawn(
            move || -> windows::core::Result<Option<RadioAccessStatus>> {
                Device::RequestAccessAsync()?.get()?;
                let kind = match which {
                    Radio::Bluetooth => RadioKind::Bluetooth,
                    Radio::Wifi => RadioKind::WiFi,
                };
                let state = if is_on {
                    RadioState::On
                } else {
                    RadioState::Off
                };
                let mut answer = None;
                for device in Device::GetRadiosAsync()?.get()? {
                    if device.Kind()? == kind {
                        answer = Some(device.SetStateAsync(state)?.get()?);
                    }
                }
                Ok(answer)
            },
        )
        .join()
        .map_err(|_| "Windows did not answer".to_string())?
        .map_err(|e| format!("Windows did not do it: {}", e.message()))?;
        match done {
            Some(RadioAccessStatus::Allowed) => Ok(()),
            Some(_) => Err("Windows does not let me change this.".into()),
            None => Err("This PC does not have it.".into()),
        }
    }

    /// The dark or the light look of Windows and its applications.
    pub fn dark_mode(is_on: bool) -> Result<(), String> {
        use windows::Win32::Foundation::{LPARAM, WPARAM};
        use windows::Win32::System::Registry::{RegSetKeyValueW, HKEY_CURRENT_USER, REG_DWORD};
        use windows::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        };
        let light = u32::from(!is_on);
        for name in [w!("AppsUseLightTheme"), w!("SystemUsesLightTheme")] {
            // SAFETY: the value is a DWORD that lives longer than the call.
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                    name,
                    REG_DWORD.0,
                    Some((&light as *const u32).cast()),
                    4,
                )
            }
            .ok()
            .map_err(|e| format!("Windows did not take it: {}", e.message()))?;
        }
        let area = w!("ImmersiveColorSet");
        // SAFETY: the text lives for the whole program. A window that hangs is left out.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                WPARAM(0),
                LPARAM(area.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                200,
                None,
            );
        }
        Ok(())
    }

    pub fn lock() -> Result<(), String> {
        run("rundll32.exe", &["user32.dll,LockWorkStation"]).map(|_| ())
    }

    pub fn sleep() -> Result<(), String> {
        run("rundll32.exe", &["powrprof.dll,SetSuspendState", "0,1,0"]).map(|_| ())
    }

    /// Windows shows its own note first, and programs can ask to save.
    pub fn power_off(restarts: bool) -> Result<(), String> {
        let how = if restarts { "/r" } else { "/s" };
        run("shutdown.exe", &[how, "/t", "5"]).map(|_| ())
    }

    pub fn empty_bin() -> Result<(), String> {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::Shell::{
            SHEmptyRecycleBinW, SHQueryRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI,
            SHERB_NOSOUND, SHQUERYRBINFO,
        };
        let mut info = SHQUERYRBINFO {
            cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the struct has its size, and no path means all drives.
        let is_known = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) }.is_ok();
        if is_known && info.i64NumItems == 0 {
            return Err("The Recycle Bin is already empty.".into());
        }
        let quiet = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
        // SAFETY: no window and no path are allowed by the call.
        unsafe { SHEmptyRecycleBinW(HWND::default(), PCWSTR::null(), quiet) }
            .map_err(|e| format!("Windows did not do it: {}", e.message()))
    }

    /// Free and full bytes of a drive.
    pub fn space(letter: char) -> Option<(u64, u64)> {
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        let root: Vec<u16> = format!("{letter}:\\\0").encode_utf16().collect();
        let (mut free, mut all) = (0_u64, 0_u64);
        // SAFETY: the text ends with a zero, and both numbers outlive the call.
        unsafe {
            GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut free), Some(&mut all), None)
        }
        .ok()?;
        Some((free, all))
    }

    /// Three short tones: a timer has ended.
    pub fn ring() {
        use windows::Win32::System::Diagnostics::Debug::Beep;
        for _ in 0..3 {
            // SAFETY: plain numbers. Without a speaker it only returns an error.
            let _ = unsafe { Beep(880, 250) };
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn the_drive_of_windows_has_space() {
        let (free, all) = super::space('C').expect("drive C");
        assert!(free <= all && all > 0);
        assert_eq!(super::space('?'), None);
    }
}
