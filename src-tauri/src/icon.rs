//! Breeze's own icon in the colour the user picked: on its windows, in the
//! taskbar, and on the shortcuts that start this copy of Breeze. The icon
//! inside the program file stays as it was built.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use breeze_core::config::{Hue, data_dir};
use tauri::image::Image;
use tauri::{AppHandle, Manager, WebviewWindow};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_RoamingAppData, IShellLinkW, KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify,
    SHGetKnownFolderPath, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetSystemMetrics, ICON_BIG, ICON_SMALL, IMAGE_ICON, LR_LOADFROMFILE, LoadImageW, SM_CXICON, SM_CXSMICON, SendMessageW, WM_SETICON,
};
use windows::core::{GUID, HSTRING, Interface, PCWSTR};

use crate::App;
use crate::tray::rgb;

/// The drawn icon: the face, and its ground from top to bottom.
const FACE: [f32; 3] = [85.0, 203.0, 177.0];
const TOP: [f32; 3] = [23.0, 58.0, 53.0];
const BOTTOM: [f32; 3] = [13.0, 36.0, 32.0];

fn drawn() -> [Image<'static>; 9] {
    [
        tauri::include_image!("icons/app/16.png"),
        tauri::include_image!("icons/app/20.png"),
        tauri::include_image!("icons/app/24.png"),
        tauri::include_image!("icons/app/32.png"),
        tauri::include_image!("icons/app/40.png"),
        tauri::include_image!("icons/app/48.png"),
        tauri::include_image!("icons/app/64.png"),
        tauri::include_image!("icons/app/128.png"),
        tauri::include_image!("icons/app/256.png"),
    ]
}

/// Every pixel lies between the ground and the face. Keep its place on that
/// line, with the face in `own` and the ground in a deep shade of it.
fn dye(px: &[u8], w: usize, own: [f32; 3]) -> Vec<u8> {
    let h = px.len() / 4 / w;
    px.chunks_exact(4)
        .enumerate()
        .flat_map(|(i, p)| {
            let down = ((i / w) as f32 + 0.5) / h as f32;
            let ground = [0, 1, 2].map(|k| TOP[k] + (BOTTOM[k] - TOP[k]) * down);
            let (mut along, mut all) = (0.0, 0.0);
            for k in 0..3 {
                along += (p[k] as f32 - ground[k]) * (FACE[k] - ground[k]);
                all += (FACE[k] - ground[k]) * (FACE[k] - ground[k]);
            }
            let t = (along / all).clamp(0.0, 1.0);
            let shade = 0.285 + (0.17 - 0.285) * down;
            let c = |k: usize| (own[k] * (shade + (1.0 - shade) * t)).round() as u8;
            [c(0), c(1), c(2), p[3]]
        })
        .collect()
}

/// An .ico with plain 32-bit pictures.
fn ico(all: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0, all.len() as u8, 0];
    let mut at = 6 + 16 * all.len() as u32;
    let mask = |n: u32| n.div_ceil(32) * 4 * n;
    for (n, _) in all {
        let size = 40 + n * n * 4 + mask(*n);
        // A size of 256 is written as 0.
        out.extend([*n as u8, *n as u8, 0, 0, 1, 0, 32, 0]);
        out.extend(size.to_le_bytes());
        out.extend(at.to_le_bytes());
        at += size;
    }
    for (n, px) in all {
        out.extend(40u32.to_le_bytes());
        out.extend(n.to_le_bytes());
        out.extend((n * 2).to_le_bytes());
        out.extend([1, 0, 32, 0]);
        out.extend([0; 24]);
        for row in px.chunks_exact(*n as usize * 4).rev() {
            out.extend(row.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]));
        }
        out.resize(out.len() + mask(*n) as usize, 0);
    }
    out
}

fn name(color: &str) -> String {
    format!("icon-{color}.ico")
}

/// The icon file in this colour, written when it is missing.
fn file(dir: &Path, (color, own, _): Hue) -> Option<PathBuf> {
    let path = dir.join(name(color));
    if !path.exists() {
        let own = rgb(own);
        let all: Vec<_> = drawn()
            .iter()
            .map(|i| (i.width(), if color == "breeze" { i.rgba().to_vec() } else { dye(i.rgba(), i.width() as usize, own) }))
            .collect();
        std::fs::create_dir_all(dir).ok()?;
        std::fs::write(&path, ico(&all)).ok()?;
    }
    Some(path)
}

/// Put the icon on one window: small in its title bar, large in the taskbar.
pub fn dress(w: &WebviewWindow, hue: Hue) {
    let (Some(path), Ok(h)) = (file(&data_dir(), hue), w.hwnd()) else { return };
    let path = HSTRING::from(path.as_os_str());
    // SAFETY: our own window. It keeps the icons for as long as it lives, and
    // there are only a few of them.
    unsafe {
        for (which, metric) in [(ICON_SMALL, SM_CXSMICON), (ICON_BIG, SM_CXICON)] {
            // Twice the plain size stays sharp when Windows enlarges it.
            let n = GetSystemMetrics(metric) * if which == ICON_BIG { 2 } else { 1 };
            if let Ok(icon) = LoadImageW(None, &path, IMAGE_ICON, n, n, LR_LOADFROMFILE) {
                SendMessageW(HWND(h.0), WM_SETICON, Some(WPARAM(which as usize)), Some(LPARAM(icon.0 as isize)));
            }
        }
    }
}

static LAST: Mutex<&str> = Mutex::new("");

/// The colour may have changed.
pub fn repaint(app: &AppHandle) {
    let hue = app.state::<App>().store.get().hue();
    if std::mem::replace(&mut *LAST.lock().unwrap(), hue.0) == hue.0 {
        return;
    }
    if let Some(w) = app.get_webview_window("settings") {
        dress(&w, hue);
    }
    std::thread::spawn(move || {
        let dir = data_dir();
        let Some(icon) = file(&dir, hue) else { return };
        // SAFETY: COM for this thread, closed again below.
        if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
            return;
        }
        if let Ok(exe) = std::env::current_exe() {
            for folder in places() {
                shortcuts(&folder, &exe, (hue.0 != "breeze").then_some(icon.as_path()));
            }
        }
        unsafe { CoUninitialize() };
        // Those of earlier colours are of no use any more.
        for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let n = old.file_name().to_string_lossy().into_owned();
            if n.starts_with("icon-") && n.ends_with(".ico") && n != name(hue.0) {
                let _ = std::fs::remove_file(old.path());
            }
        }
    });
}

/// Where Breeze's installer, or the user, puts shortcuts.
fn places() -> Vec<PathBuf> {
    let known = |id: &GUID| -> Option<PathBuf> {
        // SAFETY: the text is copied, then freed as the call wants it.
        unsafe {
            let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
            let s = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            s.map(PathBuf::from)
        }
    };
    let pinned = known(&FOLDERID_RoamingAppData).map(|p| p.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar"));
    [known(&FOLDERID_Desktop), known(&FOLDERID_Programs), pinned].into_iter().flatten().collect()
}

/// Give the shortcuts in `folder` that start `exe` this icon; None: the
/// program's own. Any other shortcut is left alone.
fn shortcuts(folder: &Path, exe: &Path, icon: Option<&Path>) -> usize {
    let mut done = 0;
    for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = f.path();
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) && recolor(&path, exe, icon).unwrap_or(false) {
            done += 1;
        }
    }
    done
}

fn recolor(lnk: &Path, exe: &Path, icon: Option<&Path>) -> windows::core::Result<bool> {
    let text = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)]);
    let at = HSTRING::from(lnk.as_os_str());
    // SAFETY: plain COM calls on this thread; the buffers outlive them.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let disk: IPersistFile = link.cast()?;
        disk.Load(&at, STGM_READWRITE)?;
        let mut target = [0u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        if !text(&target).eq_ignore_ascii_case(&exe.to_string_lossy()) {
            return Ok(false);
        }
        let (mut now, mut n) = ([0u16; 1024], 0);
        link.GetIconLocation(&mut now, &mut n)?;
        let want = icon.map(|i| i.to_string_lossy().into_owned()).unwrap_or_default();
        if text(&now).eq_ignore_ascii_case(&want) {
            return Ok(false);
        }
        link.SetIconLocation(&HSTRING::from(&want), 0)?;
        disk.Save(PCWSTR(at.as_ptr()), true)?;
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(at.as_ptr() as *const _), None);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_takes_the_colour_and_keeps_its_shape() {
        // Face, ground at the bottom, half between them, nothing.
        let px = [85, 203, 177, 255, 13, 36, 32, 255, 49, 120, 105, 255, 0, 0, 0, 0];
        let blue = dye(&px, 4, rgb("#3472d7"));
        assert_eq!(blue[..4], [0x34, 0x72, 0xd7, 255]);
        assert!(blue[4..7].iter().zip([0x34, 0x72, 0xd7]).all(|(a, b)| *a < b / 3), "{blue:?}");
        assert!(blue[10] > blue[6] && blue[10] < blue[2]);
        assert_eq!(blue[15], 0);
    }

    /// Windows reads the file, and only shortcuts to this program change.
    #[test]
    fn shortcuts_to_this_program_get_the_icon() {
        let dir = std::env::temp_dir().join(format!("breeze-icon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let icon = file(&dir, ("blue", "#3472d7", "#ff8a66")).unwrap();
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for n in [16, 32, 48, 256] {
                assert!(LoadImageW(None, &HSTRING::from(icon.as_os_str()), IMAGE_ICON, n, n, LR_LOADFROMFILE).is_ok(), "{n}");
            }
            for (name, target) in [("mine", exe.clone()), ("other", PathBuf::from(r"C:\Windows\notepad.exe"))] {
                let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                link.SetPath(&HSTRING::from(target.as_os_str())).unwrap();
                let at = HSTRING::from(dir.join(format!("{name}.lnk")).as_os_str());
                link.cast::<IPersistFile>().unwrap().Save(PCWSTR(at.as_ptr()), true).unwrap();
            }
        }
        assert_eq!(shortcuts(&dir, &exe, Some(&icon)), 1);
        // Again changes nothing; the first colour takes the icon off.
        assert_eq!(shortcuts(&dir, &exe, Some(&icon)), 0);
        assert_eq!(shortcuts(&dir, &exe, None), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
