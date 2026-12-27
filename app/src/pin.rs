//! The taskbar pin of the Tauri app, which lives in another folder: it would
//! keep opening the old app. Windows has no call to change a pin, but it is a
//! shortcut file of the user's.
#![allow(unsafe_code)]

use std::path::{Path, PathBuf};

use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READWRITE};
use windows::Win32::UI::Shell::{IShellLinkW, SHCNE_UPDATEITEM, SHCNF_PATHW, SHChangeNotify, SLGP_RAWPATH, ShellLink};
use windows::core::{HSTRING, Interface, Result};

/// Given by an installer, with the old app's file: does only this, without a window.
const FLAG: &str = "--fix-pin";

/// Points the pin at this app. Before the window, and on its own thread.
pub fn start() {
    let mut asked = std::env::args_os().skip_while(|a| a != FLAG);
    if asked.next().is_some() {
        take_over(asked.next().map(PathBuf::from));
        std::process::exit(0);
    }
    if !secousse_core::scratch_profile() {
        std::thread::spawn(|| take_over(None));
    }
}

fn folder(variable: &str) -> Option<PathBuf> {
    std::env::var_os(variable).map(PathBuf::from)
}

fn take_over(old: Option<PathBuf>) {
    let Some(new) = std::env::current_exe().ok().filter(|exe| installed(exe)) else { return };
    let (Some(local), Some(roaming)) = (folder("LOCALAPPDATA"), folder("APPDATA")) else { return };
    let old = old.unwrap_or_else(|| local.join(r"Secousse\Secousse.exe"));
    let Ok(pins) = std::fs::read_dir(roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar")) else { return };
    for pin in pins.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))) {
        match retarget(&pin, &old, &new) {
            Ok(true) => log::info!("the taskbar pin of the old app now opens this one"),
            Ok(false) => {}
            Err(e) => log::warn!("cannot read or change a taskbar pin: {e}"),
        }
    }
}

/// Not a build run from its folder: the installer leaves its uninstaller there.
fn installed(exe: &Path) -> bool {
    exe.with_file_name("unins000.exe").exists()
}

/// Whether `shortcut` opened `old`: it then opens `new`.
fn retarget(shortcut: &Path, old: &Path, new: &Path) -> Result<bool> {
    let file = HSTRING::from(shortcut);
    // SAFETY: plain COM calls on interfaces held here, with strings and a
    // buffer that outlive them.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let disk: IPersistFile = link.cast()?;
        disk.Load(&file, STGM_READWRITE)?;
        let mut target = [0_u16; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), SLGP_RAWPATH.0.cast_unsigned())?;
        if !opens(&target, old) {
            return Ok(false);
        }
        link.SetPath(&HSTRING::from(new))?;
        link.SetIconLocation(&HSTRING::from(new), 0)?;
        if let Some(dir) = new.parent() {
            link.SetWorkingDirectory(&HSTRING::from(dir))?;
        }
        disk.Save(&file, true)?;
        SHChangeNotify(SHCNE_UPDATEITEM, SHCNF_PATHW, Some(file.as_ptr().cast()), None);
    }
    Ok(true)
}

/// Whether a shortcut's target, with zeros after it, is `app`. A shortcut may
/// hold `%LOCALAPPDATA%` rather than the folder.
fn opens(target: &[u16], app: &Path) -> bool {
    let target = String::from_utf16_lossy(target.split(|c| *c == 0).next().unwrap_or_default()).to_lowercase();
    let target = match folder("LOCALAPPDATA") {
        Some(local) => target.replace("%localappdata%", &local.to_string_lossy().to_lowercase()),
        None => target,
    };
    // The same file may have two names (`RUNNER~1`): only one that exists can be asked.
    target == app.to_string_lossy().to_lowercase() || std::fs::canonicalize(target).is_ok_and(|t| std::fs::canonicalize(app).is_ok_and(|a| t == a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(shortcut: &Path) -> String {
        let mut path = [0_u16; 1024];
        // SAFETY: as in `retarget`.
        unsafe {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.cast::<IPersistFile>().unwrap().Load(&HSTRING::from(shortcut), STGM_READWRITE).unwrap();
            link.GetPath(&mut path, std::ptr::null_mut(), SLGP_RAWPATH.0.cast_unsigned()).unwrap();
        }
        String::from_utf16_lossy(path.split(|c| *c == 0).next().unwrap())
    }

    #[test]
    fn changes_only_the_old_apps_shortcut() {
        let dir = std::env::temp_dir().join(format!("secousse-pin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (old, new, other) = (dir.join("old.exe"), dir.join("new.exe"), dir.join("other.exe"));
        for f in [&old, &new, &other] {
            std::fs::write(f, "").unwrap();
        }
        let shortcut = dir.join("Secousse.lnk");
        // SAFETY: as in `retarget`.
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            link.SetPath(&HSTRING::from(old.as_path())).unwrap();
            link.cast::<IPersistFile>().unwrap().Save(&HSTRING::from(shortcut.as_path()), true).unwrap();
        }
        assert!(!retarget(&shortcut, &other, &new).unwrap());
        assert!(target(&shortcut).ends_with("old.exe"));
        assert!(retarget(&shortcut, &old, &new).unwrap());
        assert!(target(&shortcut).ends_with("new.exe"));
        assert!(!retarget(&shortcut, &old, &new).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
