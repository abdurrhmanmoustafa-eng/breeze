//! Start with Windows: one entry in the user's own Run list, visible in Task
//! Manager under Startup apps.

use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW};
use windows::core::HSTRING;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn name() -> HSTRING {
    // Tests use an entry of their own, like they do for keys.
    HSTRING::from(breeze_core::config::space())
}

fn line() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    Some(format!("\"{}\" --quiet", exe.display()))
}

fn saved() -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = size_of_val(&buf) as u32;
    // SAFETY: the buffer and its size in bytes belong together.
    let r = unsafe {
        RegGetValueW(HKEY_CURRENT_USER, &HSTRING::from(RUN), &name(), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr() as *mut _), Some(&mut size))
    };
    (r == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buf[..size as usize / 2]).trim_end_matches('\0').to_string())
}

pub fn is_on() -> bool {
    saved().is_some()
}

pub fn set(on: bool) -> Result<(), String> {
    let run = HSTRING::from(RUN);
    let r = if on {
        let text: Vec<u16> = line().ok_or("Breeze does not know where it is installed")?.encode_utf16().chain([0]).collect();
        // SAFETY: a zero-ended text and its size in bytes.
        unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &run, &name(), REG_SZ.0, Some(text.as_ptr() as *const _), text.len() as u32 * 2) }
    } else if is_on() {
        // SAFETY: plain names.
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, &run, &name()) }
    } else {
        ERROR_SUCCESS
    };
    r.ok().map_err(|e| format!("Windows did not accept the change: {}", e.message()))
}

/// Breeze was moved or updated: point the entry at where it is now.
pub fn follow() {
    if let (Some(old), Some(new)) = (saved(), line())
        && old != new
    {
        let _ = set(true);
    }
}
