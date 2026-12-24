//! `open "Name"`: bring an app forward, start it, or open a folder or link.

use freefall_windows::win::probe;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Input::KeyboardAndMouse::{INPUT, INPUT_0, INPUT_MOUSE, MOUSEINPUT, SendInput};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, IEnumShellItems, IShellItem, SHCreateItemFromParsingName, SIGDN_NORMALDISPLAY,
    SIGDN_PARENTRELATIVEPARSING, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, IsIconic, SW_RESTORE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
};
use windows::core::{HSTRING, PWSTR, w};

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    /// Its id in the shell's apps folder.
    id: String,
}

fn take(p: PWSTR) -> String {
    // SAFETY: a string the shell allocated for us, freed once.
    unsafe {
        let s = p.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s
    }
}

/// Everything in the Start menu, Store apps included.
pub fn installed() -> Vec<App> {
    let mut out = vec![];
    // SAFETY: COM is initialized on this thread; every object is released on drop.
    unsafe {
        let Ok(folder) = SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None) else {
            return out;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut one = [None];
            if items.Next(&mut one, None).is_err() {
                break;
            }
            let [Some(item)] = one else { break };
            if let (Ok(name), Ok(id)) =
                (item.GetDisplayName(SIGDN_NORMALDISPLAY), item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING))
            {
                out.push(App { name: take(name), id: take(id) });
            }
        }
    }
    out
}

fn plain(s: &str) -> String {
    let s: String = s.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Other names people use.
fn nickname(name: &str) -> &str {
    match name {
        "chrome" => "google chrome",
        "edge" | "ms edge" => "microsoft edge",
        "vscode" | "vs code" | "code" => "visual studio code",
        "explorer" | "files" | "my computer" | "this pc" => "file explorer",
        "calc" => "calculator",
        "cmd" => "command prompt",
        "word" | "excel" | "powerpoint" | "outlook" | "onenote" => name,
        "mspaint" => "paint",
        n => n,
    }
}

/// How well an app's name fits what was asked for; higher is better.
fn score(app: &str, want: &str) -> Option<i32> {
    let a = plain(app);
    if a == want {
        return Some(100);
    }
    // Uninstallers, help files and web shortcuts share the app's name.
    if ["uninstall", "help", "readme", "website", "release notes", "manual"].iter().any(|w| a.contains(w)) {
        return None;
    }
    let words: Vec<&str> = a.split(' ').collect();
    let all = want.split(' ').all(|w| words.contains(&w));
    if a.starts_with(&format!("{want} ")) {
        Some(80 - words.len() as i32)
    } else if all {
        Some(60 - words.len() as i32)
    } else if want.len() >= 4 && a.starts_with(want) {
        Some(40 - words.len() as i32)
    } else {
        None
    }
}

pub fn best<'a>(apps: &'a [App], name: &str) -> Option<&'a App> {
    let p = plain(name);
    let want = nickname(&p);
    apps.iter()
        .filter_map(|a| Some((score(&a.name, want)?, a)))
        .max_by(|(x, a), (y, b)| x.cmp(y).then(b.name.len().cmp(&a.name.len())))
        .map(|(_, a)| a)
}

/// Bring a window to the front.
pub fn focus(hwnd: isize) -> bool {
    let h = HWND(hwnd as *mut _);
    // SAFETY: plain window calls; a stale handle only fails.
    unsafe {
        if IsIconic(h).as_bool() {
            let _ = ShowWindow(h, SW_RESTORE);
        }
        if GetForegroundWindow() == h {
            return true;
        }
        // Windows lets a program change the front window only when it sent
        // the last input: an empty mouse event counts and does nothing.
        let nudge = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT { dwExtraInfo: freefall_windows::keys::EXTRA_INFO, ..Default::default() },
            },
        };
        SendInput(&[nudge], size_of::<INPUT>() as i32);
        let _ = SetForegroundWindow(h);
        for _ in 0..20 {
            if GetForegroundWindow() == h {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        GetForegroundWindow() == h
    }
}

/// An open window of the named app, topmost first.
fn running(name: &str, own_pid: u32) -> Option<isize> {
    let p = plain(name);
    let want = nickname(&p);
    probe::windows().into_iter().find_map(|(h, w)| {
        if w.owner.pid == own_pid {
            return None;
        }
        let title = probe::title(h);
        // "Inbox - Outlook", "Untitled - Paint": the app's name ends the title.
        let last = title.rsplit([' ', '\u{a0}']).next().is_some().then(|| {
            title.rsplit(" - ").next().or_else(|| title.rsplit(" – ").next()).map(plain).unwrap_or_default()
        })?;
        let class = probe::class_name(probe::hwnd(h));
        let is_folder = class == "CabinetWClass";
        if want == "file explorer" {
            return is_folder.then_some(h);
        }
        if is_folder || title.is_empty() {
            return None;
        }
        let exe = probe::image_path(w.owner.pid)
            .and_then(|p| p.rsplit('\\').next().map(|f| plain(f.trim_end_matches(".exe"))))
            .unwrap_or_default();
        (last == want || exe == want || exe == p).then_some(h)
    })
}

fn shell_open(what: &str) -> Result<(), String> {
    // SAFETY: plain strings; "open" is the default verb.
    let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(what), None, None, SW_SHOWNORMAL) };
    // Values of 32 and below are errors.
    if r.0 as isize > 32 { Ok(()) } else { Err(format!("Windows could not open it (error {})", r.0 as isize)) }
}

fn folder(name: &str) -> Option<&'static str> {
    Some(match name {
        "downloads" => "shell:Downloads",
        "documents" | "my documents" => "shell:Personal",
        "desktop" => "shell:Desktop",
        "pictures" | "photos folder" => "shell:My Pictures",
        "music" => "shell:My Music",
        "videos" => "shell:My Video",
        "recycle bin" | "trash" => "shell:RecycleBinFolder",
        "home folder" => "shell:Profile",
        _ => return None,
    })
}

/// Links are limited to the web and drafts of email: nothing that starts a
/// program or reads a file.
fn link(s: &str) -> Option<Result<String, String>> {
    let low = s.to_ascii_lowercase();
    if ["https://", "http://", "mailto:"].iter().any(|p| low.starts_with(p)) {
        return Some(Ok(s.to_string()));
    }
    if low.starts_with("ms-settings:") && low.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-')) {
        return Some(Ok(s.to_string()));
    }
    if low.contains("://") || low.starts_with("javascript:") || low.starts_with("file:") || low.starts_with("shell:") {
        return Some(Err("only web links, mailto: and ms-settings: links can be opened".into()));
    }
    let host = low.split('/').next().unwrap_or("");
    let ending = host.rsplit('.').next().unwrap_or("");
    let site = host.contains('.')
        && !host.contains(' ')
        && ending.len() >= 2
        && ending.chars().all(|c| c.is_ascii_alphabetic())
        && !["exe", "txt", "pdf", "docx", "xlsx", "lnk", "bat", "ps1", "msi", "png", "jpg"].contains(&ending);
    site.then(|| Ok(format!("https://{s}")))
}

/// What was done, for the model.
pub fn open(name: &str, apps: &mut Vec<App>) -> Result<String, String> {
    let name = name.trim();
    if let Some(l) = link(name) {
        shell_open(&l?)?;
        return Ok("opened the link".into());
    }
    let low = plain(name);
    if let Some(f) = folder(&low) {
        shell_open(f)?;
        return Ok("opened the folder".into());
    }
    if let Some(h) = running(name, std::process::id()) {
        focus(h);
        return Ok(format!("{name} was open; brought it to the front"));
    }
    if best(apps, name).is_none() {
        // Something may have been installed since the list was read.
        *apps = installed();
    }
    let Some(app) = best(apps, name) else {
        return Err(format!("no app called \"{name}\" on this PC"));
    };
    shell_open(&format!("shell:AppsFolder\\{}", app.id))?;
    Ok(format!("started {}", app.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apps(names: &[&str]) -> Vec<App> {
        names.iter().map(|n| App { name: n.to_string(), id: String::new() }).collect()
    }

    #[test]
    fn the_right_app_wins() {
        let a = apps(&["Uninstall Spotify", "Spotify", "Paint", "Paint 3D", "Google Chrome", "Visual Studio Code", "Microsoft Edge", "Word Mobile", "Word"]);
        let pick = |n| best(&a, n).map(|x| x.name.as_str());
        assert_eq!(pick("spotify"), Some("Spotify"));
        assert_eq!(pick("paint"), Some("Paint"));
        assert_eq!(pick("Chrome"), Some("Google Chrome"));
        assert_eq!(pick("vs code"), Some("Visual Studio Code"));
        assert_eq!(pick("word"), Some("Word"));
        assert_eq!(pick("photoshop"), None);
    }

    #[test]
    fn only_safe_links_open() {
        assert_eq!(link("example.com/a").unwrap().unwrap(), "https://example.com/a");
        assert_eq!(link("https://example.com").unwrap().unwrap(), "https://example.com");
        for bad in ["file:///C:/x", "javascript:alert(1)", "shell:startup", "ms-msdt://x", "search-ms://x"] {
            assert!(link(bad).unwrap().is_err(), "{bad}");
        }
        assert!(link("notes.txt").is_none());
        assert!(link("Node.js Command Prompt").is_none());
    }
}
