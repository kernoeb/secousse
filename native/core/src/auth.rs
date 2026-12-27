//! Twitch login: the browser signs in, and a server on localhost catches the
//! token. The token lives in the keychain, never in a file, and is never logged.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use crate::{APP_ID, twitch};
#[cfg(target_os = "android")]
use keyring_core as keyring;

/// The login goes to Android's own store, encrypted with a key it keeps.
#[cfg(target_os = "android")]
pub fn open_store() {
    match android_native_keyring_store::Store::new() {
        Ok(store) => keyring::set_default_store(store),
        Err(e) => log::warn!("no keystore here: the login is not kept ({})", short(&e)),
    }
}

#[cfg(not(target_os = "macos"))]
const ACCOUNT: &str = "twitch";
/// Registered as the redirect URI of Secousse's Twitch app.
const REDIRECT: &str = "http://localhost:17563";
const SCOPES: &[&str] = &[
    "channel:edit:commercial", "channel:manage:broadcast", "channel:manage:moderators",
    "channel:manage:raids", "channel:manage:vips", "channel:moderate", "chat:edit",
    "chat:read", "moderator:manage:announcements", "moderator:manage:banned_users",
    "moderator:manage:chat_messages", "moderator:manage:chat_settings", "moderator:read:chatters",
    "moderator:read:followers", "user:manage:chat_color", "user:manage:whispers",
    "user:read:chat", "user:read:email", "user:read:emotes", "user:read:follows", "user:write:chat",
];

/// None without a keychain, as on a Linux desktop with no Secret Service:
/// the login then lasts until the app quits.
#[cfg(not(target_os = "macos"))]
fn entry() -> Option<keyring::Entry> {
    keyring::Entry::new(APP_ID, ACCOUNT)
        .inspect_err(|_| log::warn!("no keychain here: the login is not kept (Linux needs a Secret Service, such as gnome-keyring)"))
        .ok()
}

/// None on a scratch profile: a test must never act as the user.
#[must_use]
pub fn stored_token() -> Option<String> {
    if crate::scratch_profile() {
        return None;
    }
    // Only the platform's error: never the stored bytes.
    read_login().inspect_err(|e| log::warn!("cannot read the login from the keychain: {e}")).ok().flatten()
}

pub fn store_token(token: Option<&str>) {
    if crate::scratch_profile() {
        return;
    }
    if let Err(e) = write_login(token) {
        log::warn!("cannot write the login to the keychain: {e}");
    }
}

#[cfg(target_os = "macos")]
fn read_login() -> Result<Option<String>, String> {
    crate::mac_login::read(APP_ID)
}

#[cfg(target_os = "macos")]
fn write_login(token: Option<&str>) -> Result<(), String> {
    token.map_or_else(|| crate::mac_login::delete(APP_ID), |t| crate::mac_login::write(APP_ID, t))
}

#[cfg(not(target_os = "macos"))]
fn read_login() -> Result<Option<String>, &'static str> {
    let Some(entry) = entry() else { return Ok(None) };
    match entry.get_password() {
        Ok(t) => Ok(Some(t).filter(|t| !t.is_empty())),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(short(&e)),
    }
}

#[cfg(not(target_os = "macos"))]
fn write_login(token: Option<&str>) -> Result<(), &'static str> {
    let Some(entry) = entry() else { return Ok(()) };
    let done = match token {
        Some(t) => entry.set_password(t),
        None => match entry.delete_credential() {
            Err(keyring::Error::NoEntry) => Ok(()),
            other => other,
        },
    };
    done.map_err(|e| short(&e))
}

#[cfg(not(target_os = "macos"))]
fn short(e: &keyring::Error) -> &'static str {
    match e {
        keyring::Error::PlatformFailure(_) => "platform failure",
        keyring::Error::NoStorageAccess(_) => "no access",
        _ => "unexpected item",
    }
}

/// The page Twitch sends the browser to, to sign in.
#[must_use]
pub fn authorize_url() -> String {
    format!(
        "https://id.twitch.tv/oauth2/authorize?client_id={}&redirect_uri={REDIRECT}&response_type=token&scope={}",
        twitch::CLIENT_ID,
        SCOPES.join("+"),
    )
}

/// Waits for the browser to come back with a token. The caller opens
/// [`authorize_url`] once this listens.
pub async fn catch_token() -> anyhow::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:17563").await?;
    loop {
        let (mut socket, _) = listener.accept().await?;
        let mut buf = vec![0u8; 8192];
        let n = socket.read(&mut buf).await.unwrap_or(0);
        let request = String::from_utf8_lossy(buf.get(..n).unwrap_or_default()).into_owned();
        // The token comes in the URL fragment, which browsers never send: the
        // first page reads it in JavaScript and calls back with it.
        if let Some(token) = callback_token(&request) {
            respond(&mut socket, DONE_PAGE).await;
            return Ok(token);
        }
        respond(&mut socket, CATCH_PAGE).await;
    }
}

fn callback_token(request: &str) -> Option<String> {
    let line = request.lines().next()?;
    let path = line.split(' ').nth(1)?;
    let token = path.strip_prefix("/callback?token=")?;
    let token = token.split('&').next()?;
    (token.len() > 10 && token.chars().all(|c| c.is_ascii_alphanumeric())).then(|| token.to_owned())
}

async fn respond(socket: &mut tokio::net::TcpStream, html: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{html}",
        html.len()
    );
    let _ = socket.write_all(response.as_bytes()).await;
}

const DONE_PAGE: &str = concat!(
    "<!DOCTYPE html><html><head><title>Secousse - Login Success</title><style>",
    "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;background:#0e0e10;color:#efeff1;display:flex;justify-content:center;align-items:center;height:100vh;margin:0;flex-direction:column}.ok{color:#00c853;font-size:24px;margin-bottom:10px}",
    "</style></head><body><div class=\"ok\">Login successful!</div><div>You can close this tab and return to Secousse.</div></body></html>"
);

/// The Tauri app's page: a spinner, then the result.
const CATCH_PAGE: &str = concat!(
    "<!DOCTYPE html><html><head><title>Secousse - Login</title><style>",
    "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;background:#0e0e10;color:#efeff1;display:flex;justify-content:center;align-items:center;height:100vh;margin:0;flex-direction:column}",
    ".spinner{border:4px solid #3f3f46;border-top:4px solid #9146ff;border-radius:50%;width:40px;height:40px;animation:spin 1s linear infinite;margin-bottom:20px}",
    "@keyframes spin{0%{transform:rotate(0deg)}100%{transform:rotate(360deg)}}.success{color:#00c853}.error{color:#ff4444}",
    "</style></head><body><div class=\"spinner\" id=\"spinner\"></div><div id=\"status\">Processing login...</div><script>",
    "const token=new URLSearchParams(location.hash.substring(1)).get('access_token');",
    "const spin=document.getElementById('spinner'),msg=document.getElementById('status');",
    "if(token){fetch('/callback?token='+encodeURIComponent(token)).then(()=>{spin.style.display='none';",
    "msg.innerHTML='<span class=\"success\">Login successful!</span><br><br>You can close this tab and return to Secousse.'})",
    ".catch(()=>{msg.innerHTML='<span class=\"error\">Failed to save token</span>'})}",
    "else{spin.style.display='none';msg.innerHTML='<span class=\"error\">No token received. Please try again.</span>'}",
    "</script></body></html>"
);

#[cfg(test)]
mod tests {
    use super::callback_token;

    #[test]
    fn reads_the_token_from_the_callback_only() {
        assert_eq!(
            callback_token("GET /callback?token=abcdefghij0123 HTTP/1.1\r\nHost: x\r\n"),
            Some("abcdefghij0123".to_owned())
        );
        assert_eq!(callback_token("GET / HTTP/1.1\r\n"), None);
        assert_eq!(callback_token("GET /callback?token=short HTTP/1.1\r\n"), None);
        assert_eq!(callback_token("GET /callback?token=abc%0D%0Adefghijk HTTP/1.1\r\n"), None);
    }

    /// Writes to the machine's real login: only on a throwaway one.
    #[cfg(not(target_os = "macos"))]
    #[test]
    #[ignore = "replaces the stored login"]
    fn keeps_the_login() {
        assert!(std::env::var_os("CI").is_some(), "not on a user's machine");
        super::store_token(Some("a-login-for-the-test"));
        assert_eq!(super::stored_token().as_deref(), Some("a-login-for-the-test"));
        super::store_token(None);
        assert_eq!(super::stored_token(), None);
    }
}
