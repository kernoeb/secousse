//! A start with the session: the app then waits for lives in the system
//! tray, without its window (see `background.rs`). On Linux and Windows the
//! login item that NSH writes gets a flag. macOS's takes none, but the system
//! says it in the event that opens the app.
#![cfg_attr(target_os = "macos", allow(unsafe_code))]

use nsh_core::element::desktop::{launch_at_login, set_launch_at_login};

#[cfg(not(target_os = "macos"))]
const FLAG: &str = "--background";

/// The app's id in `nsh.json`, which names the login item.
#[cfg(any(windows, target_os = "linux"))]
const APP_ID: &str = "com.kernoeb.secousse";

/// Whether the session may have started the app: on macOS, only
/// `by_session` tells.
pub fn maybe_by_session() -> bool {
    #[cfg(target_os = "macos")]
    return true;
    #[cfg(not(target_os = "macos"))]
    std::env::args_os().any(|a| a == FLAG)
}

/// Turns the launch with the session on or off. Gives what the system has now.
pub async fn set(on: bool) -> bool {
    match set_launch_at_login(on).await {
        #[cfg(any(windows, target_os = "linux"))]
        Ok(()) if on => {
            if let Ok(Err(e)) = secousse_core::spawn(async { mark_item() }).await {
                log::warn!("launch at login: the window will show: {e}");
            }
        }
        Ok(()) => {}
        Err(e) => log::warn!("launch at login: {e}"),
    }
    launch_at_login().await
}

/// `command` with the flag. NSH reads its program only, so the item stays its own.
#[cfg(any(windows, target_os = "linux"))]
fn flagged(command: &str) -> String {
    if command.ends_with(FLAG) { command.to_owned() } else { format!("{command} {FLAG}") }
}

#[cfg(target_os = "linux")]
fn mark_item() -> std::io::Result<()> {
    let file = gio::glib::user_config_dir().join("autostart").join(format!("{APP_ID}.desktop"));
    let entry = flagged_entry(&std::fs::read_to_string(&file)?);
    // Renamed into place: a half-written entry would start nothing.
    let new = file.with_extension("new");
    std::fs::write(&new, entry)?;
    std::fs::rename(new, file)
}

#[cfg(target_os = "linux")]
fn flagged_entry(entry: &str) -> String {
    entry.lines().map(|l| if l.starts_with("Exec=") { flagged(l) } else { l.to_owned() } + "\n").collect()
}

#[cfg(windows)]
fn mark_item() -> windows_registry::Result<()> {
    /// The most Windows takes there.
    const LONGEST: usize = 260;
    let run = windows_registry::CURRENT_USER.options().read().write().open(r"Software\Microsoft\Windows\CurrentVersion\Run")?;
    let command = flagged(&run.get_string(APP_ID)?);
    if command.encode_utf16().count() > LONGEST {
        log::warn!("launch at login: no room for {FLAG}, the window will show");
        return Ok(());
    }
    run.set_string(APP_ID, command)
}

/// Says once whether the session opened the app, when it has launched. Called
/// before that: the event is only there during it.
#[cfg(target_os = "macos")]
pub fn by_session() -> tokio::sync::oneshot::Receiver<bool> {
    use nsh_platform_macos::{objc2_app_kit::NSApplicationDidFinishLaunchingNotification, objc2_foundation::NSNotificationCenter};

    let (say, said) = tokio::sync::oneshot::channel();
    let say = std::cell::Cell::new(Some(say));
    let block = block2::RcBlock::new(move |_| {
        if let Some(say) = say.take() {
            let _ = say.send(opened_at_login());
        }
    });
    // SAFETY: the notification is posted on the main thread, where the block
    // was made and where it runs, as it has no queue. The centre keeps both.
    unsafe {
        NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(NSApplicationDidFinishLaunchingNotification), None, None, &block);
    }
    said
}

#[cfg(target_os = "macos")]
fn opened_at_login() -> bool {
    use nsh_platform_macos::{
        objc2::{msg_send, rc::Retained},
        objc2_foundation::{NSAppleEventDescriptor, NSAppleEventManager},
    };

    /// `kAEOpenApplication`, `keyAEPropData` and `keyAELaunchedAsLogInItem`.
    const OPEN: u32 = u32::from_be_bytes(*b"oapp");
    const DATA: u32 = u32::from_be_bytes(*b"prdt");
    const AT_LOGIN: u32 = u32::from_be_bytes(*b"lgit");
    let Some(event) = NSAppleEventManager::sharedAppleEventManager().currentAppleEvent() else { return false };
    // SAFETY: the types are those of `NSAppleEventDescriptor.h`; a missing
    // parameter is nil.
    let (id, data): (u32, Option<Retained<NSAppleEventDescriptor>>) = unsafe { (msg_send![&event, eventID], msg_send![&event, paramDescriptorForKeyword: DATA]) };
    id == OPEN && data.is_some_and(|d| d.enumCodeValue() == AT_LOGIN)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::flagged_entry;

    #[test]
    fn flags_the_command_once() {
        let entry = "[Desktop Entry]\nExec=\"/opt/My Apps/secousse\"\nTryExec=/opt/My Apps/secousse\n";
        let flagged = "[Desktop Entry]\nExec=\"/opt/My Apps/secousse\" --background\nTryExec=/opt/My Apps/secousse\n";
        assert_eq!(flagged_entry(entry), flagged);
        assert_eq!(flagged_entry(flagged), flagged);
    }
}
