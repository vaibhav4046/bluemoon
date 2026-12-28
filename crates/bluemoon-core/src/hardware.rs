//! Native hardware and power telemetry for adaptive cross-device tuning.
//!
//! Probes architecture (x86_64, ARM64), logical CPU count, physical RAM, and
//! AC/battery status so capture rate, frame size, JPEG quality, UIA table
//! budget, and recommended local VLM adapt automatically across tablets, thin
//! laptops, desktops, and high-VRAM workstations.

use serde::{Deserialize, Serialize};

/// The local date as a number, for example 20261225.
pub fn local_day() -> u32 {
    #[cfg(windows)]
    {
        // SAFETY: the call takes nothing and only fills its result.
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        u32::from(t.wYear) * 10_000 + u32::from(t.wMonth) * 100 + u32::from(t.wDay)
    }
    #[cfg(not(windows))]
    0
}

/// The local time: hour, minute and second.
pub fn local_time() -> (u32, u32, u32) {
    #[cfg(windows)]
    {
        // SAFETY: the call takes nothing and only fills its result.
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        (t.wHour.into(), t.wMinute.into(), t.wSecond.into())
    }
    #[cfg(not(windows))]
    (0, 0, 0)
}

/// The day of the week, 0 is Sunday.
pub fn local_weekday() -> usize {
    #[cfg(windows)]
    {
        // SAFETY: as above.
        unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }
            .wDayOfWeek
            .into()
    }
    #[cfg(not(windows))]
    0
}

/// Coarse capability tier derived from live memory, core count, and power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceTier {
    EcoLaptop,
    Balanced,
    Workstation,
}

impl DeviceTier {
    pub fn as_str(self) -> &'static str {
        match self {
            DeviceTier::EcoLaptop => "eco-laptop",
            DeviceTier::Balanced => "balanced",
            DeviceTier::Workstation => "workstation",
        }
    }
}

/// Capture and model sizing recommended for a [`DeviceTier`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AdaptiveTuning {
    pub fps: f64,
    pub max_edge: u32,
    pub jpeg_quality: u8,
    pub uia_max_elements: usize,
    pub recommended_local_model: String,
}

/// Snapshot of the local machine's compute and power state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HardwareProfile {
    pub arch: String,
    pub cpu_cores: usize,
    pub total_ram_mb: u64,
    pub available_ram_mb: u64,
    pub on_battery: bool,
    pub battery_percent: Option<u8>,
    pub tier: DeviceTier,
    pub tuning: AdaptiveTuning,
}

impl HardwareProfile {
    /// Classify any machine deterministically from raw telemetry.
    pub fn from_metrics(
        arch: impl Into<String>,
        cpu_cores: usize,
        total_ram_mb: u64,
        available_ram_mb: u64,
        on_battery: bool,
        battery_percent: Option<u8>,
    ) -> Self {
        let cores = cpu_cores.max(1);
        let tier = if on_battery || total_ram_mb <= 8192 || cores <= 4 {
            DeviceTier::EcoLaptop
        } else if total_ram_mb >= 24576 && cores >= 8 {
            DeviceTier::Workstation
        } else {
            DeviceTier::Balanced
        };
        let tuning = match tier {
            DeviceTier::EcoLaptop => AdaptiveTuning {
                fps: 2.0,
                max_edge: 1024,
                jpeg_quality: 68,
                uia_max_elements: 90,
                recommended_local_model: "ollama:qwen2.5-vl:3b".into(),
            },
            DeviceTier::Balanced => AdaptiveTuning {
                fps: 4.0,
                max_edge: 1280,
                jpeg_quality: 75,
                uia_max_elements: 150,
                recommended_local_model: "ollama:qwen2.5-vl:7b".into(),
            },
            DeviceTier::Workstation => AdaptiveTuning {
                fps: 6.0,
                max_edge: 1568,
                jpeg_quality: 82,
                uia_max_elements: 150,
                recommended_local_model: "ollama:qwen2.5-vl:32b".into(),
            },
        };
        Self {
            arch: arch.into(),
            cpu_cores: cores,
            total_ram_mb,
            available_ram_mb,
            on_battery,
            battery_percent,
            tier,
            tuning,
        }
    }

    /// Detect the current host hardware and power profile.
    pub fn detect() -> Self {
        let arch = std::env::consts::ARCH.to_string();
        let cpu_cores = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        let (total_ram_mb, available_ram_mb) = query_memory_mb();
        let (on_battery, battery_percent) = query_power_status();
        Self::from_metrics(
            arch,
            cpu_cores,
            total_ram_mb,
            available_ram_mb,
            on_battery,
            battery_percent,
        )
    }

    /// One-line human summary for CLI doctor and the local dashboard.
    pub fn summary(&self) -> String {
        let power = match (self.on_battery, self.battery_percent) {
            (true, Some(p)) => format!("battery {p}%"),
            (true, None) => "battery".to_string(),
            (false, _) => "AC power".to_string(),
        };
        format!(
            "{} ({}, {} cores, {:.1} GB RAM, {}, {:.0} fps / {} px)",
            self.tier.as_str(),
            self.arch,
            self.cpu_cores,
            self.total_ram_mb as f64 / 1024.0,
            power,
            self.tuning.fps,
            self.tuning.max_edge,
        )
    }
}

#[cfg(windows)]
fn query_memory_mb() -> (u64, u64) {
    use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut mem = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `mem.dwLength` is initialized to the exact struct size.
    if unsafe { GlobalMemoryStatusEx(&mut mem) }.is_ok() {
        (
            mem.ullTotalPhys / (1024 * 1024),
            mem.ullAvailPhys / (1024 * 1024),
        )
    } else {
        (16384, 8192)
    }
}

#[cfg(not(windows))]
fn query_memory_mb() -> (u64, u64) {
    (16384, 8192)
}

#[cfg(windows)]
fn query_power_status() -> (bool, Option<u8>) {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid out-pointer of `SYSTEM_POWER_STATUS`.
    if unsafe { GetSystemPowerStatus(&mut status) }.is_ok() {
        // ACLineStatus == 0 means offline (running on battery). 255 = unknown.
        let on_battery = status.ACLineStatus == 0;
        let pct = (status.BatteryLifePercent <= 100).then_some(status.BatteryLifePercent);
        (on_battery, pct)
    } else {
        (false, None)
    }
}

#[cfg(not(windows))]
fn query_power_status() -> (bool, Option<u8>) {
    (false, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_all_three_device_tiers() {
        let eco = HardwareProfile::from_metrics("aarch64", 8, 16384, 8192, true, Some(54));
        assert_eq!(eco.tier, DeviceTier::EcoLaptop);
        assert_eq!(eco.tuning.fps, 2.0);
        assert_eq!(eco.tuning.max_edge, 1024);

        let low_ram = HardwareProfile::from_metrics("x86_64", 8, 8192, 4096, false, None);
        assert_eq!(low_ram.tier, DeviceTier::EcoLaptop);

        let balanced = HardwareProfile::from_metrics("x86_64", 8, 16384, 9000, false, None);
        assert_eq!(balanced.tier, DeviceTier::Balanced);
        assert_eq!(balanced.tuning.max_edge, 1280);

        let ws = HardwareProfile::from_metrics("x86_64", 16, 32768, 20000, false, None);
        assert_eq!(ws.tier, DeviceTier::Workstation);
        assert_eq!(ws.tuning.fps, 6.0);
        assert_eq!(ws.tuning.max_edge, 1568);
    }

    #[test]
    fn live_detect_returns_positive_resources() {
        let hw = HardwareProfile::detect();
        assert!(!hw.arch.is_empty());
        assert!(hw.cpu_cores >= 1);
        assert!(hw.total_ram_mb > 0);
        assert!(!hw.summary().is_empty());
    }
}
