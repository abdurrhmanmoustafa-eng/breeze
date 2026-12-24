//! The user's local date and time, for "tomorrow" and "this evening".

use windows::Win32::System::SystemInformation::GetLocalTime;

/// `2026-12-24`, for the cost meter.
pub fn today() -> String {
    // SAFETY: a plain query.
    let t = unsafe { GetLocalTime() };
    format!("{}-{:02}-{:02}", t.wYear, t.wMonth, t.wDay)
}

pub fn now() -> String {
    const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    // SAFETY: a plain query.
    let t = unsafe { GetLocalTime() };
    let day = DAYS.get(t.wDayOfWeek as usize).unwrap_or(&"");
    format!("{day} {}-{:02}-{:02} {:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute)
}
