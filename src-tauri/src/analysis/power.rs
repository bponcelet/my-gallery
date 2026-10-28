//! Power source detection, to pause analysis on battery power.

/// Whether the computer runs on battery (false when unknown or on desktops).
#[cfg(windows)]
pub fn on_battery() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut status = SYSTEM_POWER_STATUS::default();
    // ACLineStatus: 0 offline (battery), 1 online, 255 unknown.
    unsafe { GetSystemPowerStatus(&mut status) }.is_ok() && status.ACLineStatus == 0
}

#[cfg(target_os = "macos")]
pub fn on_battery() -> bool {
    // First line: "Now drawing from 'Battery Power'" or "'AC Power'".
    std::process::Command::new("pmset")
        .args(["-g", "batt"])
        .output()
        .map(|output| String::from_utf8_lossy(&output.stdout).contains("'Battery Power'"))
        .unwrap_or(false)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn on_battery() -> bool {
    false
}
