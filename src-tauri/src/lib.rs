pub mod twitch;
pub mod chat;
pub mod emotes;
pub mod emote_decoder;
#[cfg(target_os = "macos")]
mod mac_update;
#[cfg(target_os = "macos")]
mod menu;

use log::{info, debug, error};
use std::collections::{HashMap, HashSet};
use tauri::{State, Window, Manager, Emitter};
use twitch::TwitchClient;
use tokio::sync::Mutex;
use emotes::Emote;
use tauri_plugin_store::StoreExt;

#[cfg(target_os = "windows")]
fn apply_dark_titlebar(window: &tauri::WebviewWindow) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
    };

    if let Ok(hwnd) = window.hwnd() {
        let set = |attr, value: u32| unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                attr,
                &value as *const _ as *const _,
                std::mem::size_of::<u32>() as u32,
            );
        };
        // BOOL TRUE
        set(DWMWA_USE_IMMERSIVE_DARK_MODE, 1);
        // COLORREF format: 0x00BBGGRR — caption #1c1c27 (matches --color-surface-alt), text #f5f5f5
        set(DWMWA_CAPTION_COLOR, 0x0027_1C_1C);
        set(DWMWA_TEXT_COLOR, 0x00F5_F5_F5);
    }
}

#[cfg(target_os = "macos")]
fn apply_dark_titlebar(window: &tauri::WebviewWindow) {
    // AppKit only accepts these from the main thread, and macOS 15 traps
    // instead of tolerating it. `open_popout` is an async command, so it runs
    // on a tokio worker and must hop back.
    let win = window.clone();
    let _ = window.run_on_main_thread(move || {
        use cocoa::appkit::{NSColor, NSWindow};
        use cocoa::base::{id, nil};
        use cocoa::foundation::NSString;
        use objc::{class, msg_send, sel, sel_impl};

        let Ok(ns_window_ptr) = win.ns_window() else { return };
        let ns_window = ns_window_ptr as id;
        unsafe {
            // Force NSAppearanceNameDarkAqua so the title bar text stays light
            // regardless of the user's system appearance. Without this, the title
            // ("Secousse") renders in default-black against our dark NSColor bg.
            let name = NSString::alloc(nil).init_str("NSAppearanceNameDarkAqua");
            let appearance: id = msg_send![class!(NSAppearance), appearanceNamed: name];
            let _: () = msg_send![ns_window, setAppearance: appearance];

            // #1c1c27 — matches --color-surface-alt (the Navbar background)
            let bg_color = NSColor::colorWithRed_green_blue_alpha_(
                nil,
                28.0 / 255.0,
                28.0 / 255.0,
                39.0 / 255.0,
                1.0,
            );
            ns_window.setBackgroundColor_(bg_color);
        }
    });
}

pub struct WatchState {
    pub channel_login: String,
    pub channel_id: String,
    pub stream_id: String,
    pub user_id: String,
}

// One IRC connection per channel. A single slot used to be enough, but a
// pop-out then stole the sender from the main window and its messages went to
// the wrong channel. Subscribers are ids, not a count, so releasing twice (JS
// unmount plus window destroy) cannot close a connection someone else still uses.
pub struct ChatEntry {
    pub sender: tokio::sync::mpsc::Sender<chat::OutgoingMessage>,
    pub read_task: tokio::task::JoinHandle<()>,
    pub write_task: tokio::task::JoinHandle<()>,
    pub subscribers: HashSet<String>,
    /// An anonymous connection can read but not write: Twitch drops its sends
    /// without a notice. Logging in mid-session must rebuild it, not reuse it.
    pub authenticated: bool,
}

impl ChatEntry {
    fn abort(&self) {
        self.read_task.abort();
        self.write_task.abort();
    }
}

pub struct AppState {
    pub twitch_client: Mutex<TwitchClient>,
    pub http_client: reqwest::Client,
    pub chats: Mutex<HashMap<String, ChatEntry>>,
    pub watch_state: Mutex<Option<WatchState>>,
    pub cached_username: Mutex<Option<String>>,
}

#[tauri::command]
async fn show_main_window(window: Window) {
    let _ = window.show();
}

const POPOUT_LABEL_PREFIX: &str = "popout-";
const POPOUT_QUERY_PARAM: &str = "popout";

#[tauri::command]
async fn open_popout(app: tauri::AppHandle, channel: String) -> Result<(), String> {
    let channel = channel.trim().to_lowercase();
    if channel.is_empty() {
        return Err("empty channel".to_string());
    }
    let label = format!("{}{}", POPOUT_LABEL_PREFIX, channel);

    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }

    let url = format!("index.html?{}={}", POPOUT_QUERY_PARAM, channel);
    let builder = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App(url.into()))
        .title(format!("Secousse — {}", channel))
        .inner_size(960.0, 540.0)
        .min_inner_size(320.0, 180.0);

    #[cfg(target_os = "macos")]
    let builder = builder.title_bar_style(tauri::TitleBarStyle::Transparent);

    #[allow(unused_variables)]
    let window = builder.build().map_err(|e| e.to_string())?;

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    apply_dark_titlebar(&window);

    Ok(())
}

#[tauri::command]
async fn get_stream_url(state: State<'_, AppState>, login: String) -> Result<String, String> {
    let client = state.twitch_client.lock().await.clone();
    let token = client.get_playback_access_token(&login).await.map_err(|e| format!("{e:#}"))?;
    Ok(client.get_usher_url(&login, &token))
}

#[tauri::command]
async fn get_vod_playback(state: State<'_, AppState>, vod_id: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_vod_playback(&vod_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_user_info(state: State<'_, AppState>, login: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_user_info(&login).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_users_info(state: State<'_, AppState>, logins: Vec<String>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_users_info(logins).await.map_err(|e| format!("{e:#}"))
}

/// Rebuild the macOS menu bar in the UI language. Other platforms have no menu bar.
#[tauri::command]
fn set_menu_language(app: tauri::AppHandle, language: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let menu = menu::build(&app, &language).map_err(|e| e.to_string())?;
        app.set_menu(menu).map_err(|e| e.to_string())?;
    }
    #[cfg(not(target_os = "macos"))]
    let _ = (app, language);
    Ok(())
}

#[tauri::command]
async fn get_collaborations(state: State<'_, AppState>, channel_ids: Vec<String>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_collaborations(channel_ids).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_self_info(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    if !client.is_authenticated() {
        return Err("Not logged in".to_string());
    }
    let result = client.get_self_info().await.map_err(|e| format!("{e:#}"))?;

    if let Some(username) = result.get("viewer").and_then(|v| v.get("login")).and_then(|l| l.as_str()) {
        *state.cached_username.lock().await = Some(username.to_string());
    }

    Ok(result)
}

#[tauri::command]
async fn get_followed_channels(state: State<'_, AppState>, user_id: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    if !client.is_authenticated() {
        return Err("Not logged in".to_string());
    }
    client.get_followed_channels(&user_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_global_badges(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_global_badges().await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_channel_badges(state: State<'_, AppState>, channel_id: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_channel_badges(&channel_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_channel_emotes(channel_id: String) -> Result<Vec<Emote>, String> {
    let mut all_emotes = Vec::new();
    let (stv, bttv, ffz) = tokio::join!(
        emotes::fetch_7tv_emotes(&channel_id),
        emotes::fetch_bttv_emotes(&channel_id),
        emotes::fetch_ffz_emotes(&channel_id)
    );
    all_emotes.extend(stv);
    all_emotes.extend(bttv);
    all_emotes.extend(ffz);
    Ok(all_emotes)
}

#[tauri::command]
async fn get_global_emotes() -> Result<Vec<Emote>, String> {
    Ok(emotes::fetch_global_emotes().await)
}

#[tauri::command]
async fn get_twitch_global_emotes(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_twitch_global_emotes().await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_twitch_channel_emotes(state: State<'_, AppState>, channel_id: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_twitch_channel_emotes(&channel_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn connect_to_chat(
    state: State<'_, AppState>,
    window: Window,
    channel: String,
    subscriber: String,
) -> Result<(), String> {
    let channel = channel.trim().to_lowercase();

    let access_token = {
        let client = state.twitch_client.lock().await;
        client.access_token.clone()
    };
    let authenticated = access_token.is_some();

    // Held across the connect below so two windows opening the same channel at
    // once cannot each build a connection.
    let mut chats = state.chats.lock().await;

    let reusable = chats.get(&channel)
        .is_some_and(|e| !e.read_task.is_finished() && e.authenticated == authenticated);
    if reusable {
        let entry = chats.get_mut(&channel).expect("checked above");
        entry.subscribers.insert(subscriber);
        debug!("[connect_to_chat] Reusing #{} ({} subscribers)", channel, entry.subscribers.len());
        return Ok(());
    }

    // Either the socket died or the login state changed. Both mean a rebuild,
    // and the existing subscribers are waiting for exactly this one.
    let mut subscribers = match chats.remove(&channel) {
        Some(stale) => {
            stale.abort();
            info!("[connect_to_chat] Rebuilding connection for #{}", channel);
            stale.subscribers
        }
        None => HashSet::new(),
    };
    subscribers.insert(subscriber);

    // Bounded because the map lock is held throughout: neither the self-info
    // call nor the websocket handshake has a timeout of its own, and a hung one
    // would freeze chat in every window, closing pop-outs included.
    let connect = async {
        // If authenticated, get the username (use cache if available)
        let username: Option<String> = if authenticated {
            let cached = state.cached_username.lock().await.clone();
            if let Some(user) = cached {
                info!("[connect_to_chat] Using cached username: {}", user);
                Some(user)
            } else {
                let client = state.twitch_client.lock().await.clone();
                match client.get_self_info().await {
                    Ok(data) => {
                        let username = data.get("viewer").and_then(|v| v.get("login")).and_then(|l| l.as_str()).map(|s| s.to_string());
                        info!("[connect_to_chat] Got username from API: {:?}", username);
                        if let Some(ref user) = username {
                            *state.cached_username.lock().await = Some(user.clone());
                        }
                        username
                    },
                    Err(e) => {
                        error!("[connect_to_chat] Failed to get self_info: {}", e);
                        None
                    },
                }
            }
        } else {
            info!("[connect_to_chat] No access_token, connecting anonymously");
            None
        };

        chat::connect_chat(channel.clone(), window, access_token, username).await
    };

    match tokio::time::timeout(std::time::Duration::from_secs(20), connect).await {
        Ok(Ok(connection)) => {
            info!("Chat connected to #{} ({} subscribers)", channel, subscribers.len());
            chats.insert(channel, ChatEntry {
                sender: connection.sender,
                read_task: connection.read_task,
                write_task: connection.write_task,
                subscribers,
                authenticated,
            });
            Ok(())
        }
        Ok(Err(e)) => {
            error!("Chat connection error: {}", e);
            Err(e.to_string())
        }
        Err(_) => {
            error!("[connect_to_chat] Timed out connecting to #{}", channel);
            Err(format!("Timed out connecting to #{}", channel))
        }
    }
}

#[tauri::command]
async fn disconnect_from_chat(state: State<'_, AppState>, channel: String, subscriber: String) -> Result<(), String> {
    let channel = channel.trim().to_lowercase();
    let mut chats = state.chats.lock().await;

    let Some(entry) = chats.get_mut(&channel) else { return Ok(()) };
    entry.subscribers.remove(&subscriber);
    if !entry.subscribers.is_empty() {
        debug!("[disconnect_from_chat] #{} still has {} subscribers", channel, entry.subscribers.len());
        return Ok(());
    }

    if let Some(entry) = chats.remove(&channel) {
        entry.abort();
        info!("[disconnect_from_chat] Closed #{}", channel);
    }
    Ok(())
}

#[tauri::command]
async fn send_chat_message(
    state: State<'_, AppState>,
    channel: String,
    message: String,
    reply: Option<chat::ReplyParent>,
) -> Result<(), String> {
    let channel = channel.trim().to_lowercase();
    // A line break ends an IRC command: the next line would go out as a raw command.
    let message = message.replace(['\r', '\n'], " ");
    debug!("[send_chat_message] Attempting to send to #{}: {}", channel, message);

    let chats = state.chats.lock().await;
    let Some(entry) = chats.get(&channel) else {
        error!("[send_chat_message] Not connected to #{}", channel);
        return Err(format!("Not connected to #{}", channel));
    };

    entry.sender.send(chat::OutgoingMessage { text: message, reply }).await.map_err(|e| {
        error!("[send_chat_message] Send error on #{}: {}", channel, e);
        e.to_string()
    })
}

#[tauri::command]
async fn update_watch_state(
    state: State<'_, AppState>, 
    channel_login: String, 
    channel_id: String, 
    stream_id: String, 
    user_id: String
) -> Result<(), String> {
    let mut watch_lock = state.watch_state.lock().await;
    *watch_lock = Some(WatchState {
        channel_login,
        channel_id,
        stream_id,
        user_id,
    });
    Ok(())
}

#[tauri::command]
async fn login(handle: tauri::AppHandle) -> Result<(), String> {
    let scopes = [
        "channel:edit:commercial", "channel:manage:broadcast", "channel:manage:moderators",
        "channel:manage:raids", "channel:manage:vips", "channel:moderate", "chat:edit",
        "chat:read", "moderator:manage:announcements", "moderator:manage:banned_users",
        "moderator:manage:chat_messages", "moderator:manage:chat_settings", "moderator:read:chatters",
        "moderator:read:followers", "user:manage:chat_color", "user:manage:whispers",
        "user:read:chat", "user:read:email", "user:read:emotes", "user:read:follows", "user:write:chat",
    ].join("+");

    let client_id = twitch::CLIENT_ID;
    let redirect_uri = "http://localhost:17563";
    
    let auth_url = format!(
        "https://id.twitch.tv/oauth2/authorize?client_id={}&redirect_uri={}&response_type=token&scope={}",
        client_id, redirect_uri, scopes
    );

    let handle_clone = handle.clone();
    
    // Start a local HTTP server to capture the OAuth redirect
    tauri::async_runtime::spawn(async move {
        use tokio::net::TcpListener;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        
        let listener = match TcpListener::bind("127.0.0.1:17563").await {
            Ok(l) => l,
            Err(e) => {
                error!("Failed to start OAuth callback server: {}", e);
                return;
            }
        };
        
        info!("OAuth callback server listening on http://localhost:17563");
        
        // Keep server running until we get a token
        loop {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0; 8192];
                if let Ok(n) = socket.read(&mut buffer).await {
                    let request = String::from_utf8_lossy(&buffer[..n]);
                    
                    // Check if this is the callback with the token
                    if request.contains("/callback?token=") {
                        if let Some(start) = request.find("token=") {
                            let token_start = start + 6;
                            let token_end = request[token_start..].find([' ', '&', '\r', '\n'])
                                .map(|i| token_start + i)
                                .unwrap_or(request.len());
                            let token = request[token_start..token_end].to_string();
                            
                            if token.len() > 10 {
                                info!("Token captured! Length: {}", token.len());
                                
                                // Update the client
                                {
                                    let state = handle_clone.state::<AppState>();
                                    let mut client_lock = state.twitch_client.lock().await;
                                    let device_id = client_lock.get_device_id().to_string();
                                    *client_lock = TwitchClient::new(Some(token.clone()), Some(device_id));
                                    info!("TwitchClient state updated with new token");
                                }
                                
                                // Save token
                                if let Ok(store) = handle_clone.store("settings.bin") {
                                    store.set("access_token", serde_json::Value::String(token.clone()));
                                    let _ = store.save();
                                    info!("Token saved to disk");
                                }
                                
                                // Emit success event
                                let _ = handle_clone.emit("login-success", token);
                                
                                // Send success response
                                let html = r#"<!DOCTYPE html>
<html>
<head><title>Secousse - Login Success</title>
<style>
body { font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif; background: #0e0e10; color: #efeff1; display: flex; justify-content: center; align-items: center; height: 100vh; margin: 0; flex-direction: column; }
.success { color: #00c853; font-size: 24px; margin-bottom: 10px; }
</style>
</head>
<body>
<div class="success">Login successful!</div>
<div>You can close this tab and return to Secousse.</div>
</body>
</html>"#;
                                let response = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
                                    html.len(), html
                                );
                                let _ = socket.write_all(response.as_bytes()).await;
                                
                                info!("Login complete - server stopping");
                                break;
                            }
                        }
                    }
                    
                    // Serve the token extraction page
                    // The token comes in the URL fragment (#access_token=...)
                    // which browsers don't send to servers, so we extract it via JS
                    let html = r#"<!DOCTYPE html>
<html>
<head><title>Secousse - Login</title>
<style>
body { font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif; background: #0e0e10; color: #efeff1; display: flex; justify-content: center; align-items: center; height: 100vh; margin: 0; flex-direction: column; }
.spinner { border: 4px solid #3f3f46; border-top: 4px solid #9146ff; border-radius: 50%; width: 40px; height: 40px; animation: spin 1s linear infinite; margin-bottom: 20px; }
@keyframes spin { 0% { transform: rotate(0deg); } 100% { transform: rotate(360deg); } }
.success { color: #00c853; }
.error { color: #ff4444; }
</style>
</head>
<body>
<div class="spinner" id="spinner"></div>
<div id="status">Processing login...</div>
<script>
const hash = window.location.hash.substring(1);
const params = new URLSearchParams(hash);
const token = params.get('access_token');
if (token) {
    fetch('/callback?token=' + token)
        .then(() => {
            document.getElementById('spinner').style.display = 'none';
            document.getElementById('status').innerHTML = '<span class="success">Login successful!</span><br><br>You can close this tab and return to Secousse.';
        })
        .catch(() => {
            document.getElementById('status').innerHTML = '<span class="error">Failed to save token</span>';
        });
} else {
    document.getElementById('spinner').style.display = 'none';
    document.getElementById('status').innerHTML = '<span class="error">No token received. Please try again.</span>';
}
</script>
</body>
</html>"#;
                    
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{}",
                        html.len(), html
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                }
            }
        }
    });
    
    // Open the auth URL in the default browser
    tauri_plugin_opener::open_url(&auth_url, None::<&str>).map_err(|e| e.to_string())?;
    
    Ok(())
}

#[tauri::command]
async fn logout(state: State<'_, AppState>, handle: tauri::AppHandle) -> Result<(), String> {
    let mut client_lock = state.twitch_client.lock().await;
    let device_id = client_lock.get_device_id().to_string();
    *client_lock = TwitchClient::new(None, Some(device_id));
    if let Ok(store) = handle.store("settings.bin") {
        store.delete("access_token");
        let _ = store.save();
    }
    Ok(())
}

#[tauri::command]
async fn is_logged_in(state: State<'_, AppState>) -> Result<bool, String> {
    let client = state.twitch_client.lock().await;
    Ok(client.is_authenticated())
}

#[tauri::command]
async fn set_access_token(state: State<'_, AppState>, token: String) -> Result<(), String> {
    let mut client_lock = state.twitch_client.lock().await;
    let device_id = client_lock.get_device_id().to_string();
    *client_lock = TwitchClient::new(Some(token), Some(device_id));
    Ok(())
}

#[tauri::command]
async fn search_channels(state: State<'_, AppState>, query: String) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.search_channels(&query).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn follow_channel(state: State<'_, AppState>, from_user_id: String, to_user_id: String) -> Result<(), String> {
    let client = state.twitch_client.lock().await.clone();
    if !client.is_authenticated() {
        return Err("Must be logged in to follow".to_string());
    }
    client.follow_user(&from_user_id, &to_user_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn unfollow_channel(state: State<'_, AppState>, from_user_id: String, to_user_id: String) -> Result<(), String> {
    let client = state.twitch_client.lock().await.clone();
    if !client.is_authenticated() {
        return Err("Must be logged in to unfollow".to_string());
    }
    client.unfollow_user(&from_user_id, &to_user_id).await.map_err(|e| format!("{e:#}"))
}

#[tauri::command]
async fn get_top_streams(state: State<'_, AppState>, limit: Option<u32>) -> Result<serde_json::Value, String> {
    let client = state.twitch_client.lock().await.clone();
    client.get_top_streams(limit.unwrap_or(30)).await.map_err(|e| format!("{e:#}"))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    rustls::crypto::aws_lc_rs::default_provider()
        .install_default()
        .expect("Failed to install default CryptoProvider");

    tauri::Builder::default()
        .plugin(tauri_plugin_log::Builder::new()
            .level(log::LevelFilter::Info)
            .clear_targets()
            .target(tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout))
            // Production builds have no console; without a file target the
            // app emits zero diagnostics on disk. LogDir resolves to the
            // platform's app log dir (macOS: ~/Library/Logs/<id>, Windows:
            // %LOCALAPPDATA%\<id>\logs, Linux: ~/.local/share/<id>/logs).
            .target(tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::LogDir { file_name: None }))
            // Cap log volume: rotate at 5 MB and keep only the previous
            // archive — long-running sessions otherwise grow the file
            // unboundedly (HLS variant playlists tick every few seconds).
            .max_file_size(5 * 1024 * 1024)
            .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepOne)
            .build())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        // A closed pop-out never runs its React cleanup, so release its chat
        // subscriptions here or its connections would outlive the window.
        .on_window_event(|window, event| {
            if !matches!(event, tauri::WindowEvent::Destroyed) {
                return;
            }
            let prefix = format!("{}:", window.label());
            let app = window.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = app.state::<AppState>();
                let mut chats = state.chats.lock().await;
                chats.retain(|channel, entry| {
                    entry.subscribers.retain(|s| !s.starts_with(&prefix));
                    if entry.subscribers.is_empty() {
                        entry.abort();
                        info!("[window closed] Closed chat #{}", channel);
                        false
                    } else {
                        true
                    }
                });
            });
        })
        .setup(|app| {
            // Create window programmatically with full control
            use tauri::WebviewWindowBuilder;

            let win_builder = WebviewWindowBuilder::new(app, "main", tauri::WebviewUrl::App("index.html".into()))
                .title("Secousse")
                .inner_size(1440.0, 900.0)
                .min_inner_size(900.0, 700.0)
                .visible(false);

            #[cfg(target_os = "macos")]
            let win_builder = win_builder.title_bar_style(tauri::TitleBarStyle::Transparent);

            let window = win_builder.build()?;

            #[cfg(any(target_os = "windows", target_os = "macos"))]
            apply_dark_titlebar(&window);

            #[cfg(target_os = "macos")]
            mac_update::start(app.handle());

            // Safety fallback: Force show window after 2s if frontend doesn't signal ready
            // This prevents the app from being "invisible" if JS crashes
            let window_clone = window.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
                let _ = window_clone.show();
            });
            
            let store = app.store("settings.bin")?;
            let device_id = store.get("device_id").and_then(|v| v.as_str().map(|s| s.to_string()));
            let access_token = store.get("access_token").and_then(|v| v.as_str().map(|s| s.to_string()));
            
            // Create client (token will be validated asynchronously)
            let client = TwitchClient::new(access_token.clone(), device_id.clone());
            
            if device_id.is_none() {
                let new_id = client.get_device_id().to_string();
                store.set("device_id", serde_json::Value::String(new_id));
                let _ = store.save();
            }
            
            let http_client = client.client.clone();
            app.manage(AppState {
                twitch_client: Mutex::new(client),
                http_client,
                chats: Mutex::new(HashMap::new()),
                watch_state: Mutex::new(None),
                cached_username: Mutex::new(None),
            });

            // Validate token on startup
            if access_token.is_some() {
                let handle = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let state = handle.state::<AppState>();
                    let client = state.twitch_client.lock().await.clone();

                    match client.get_self_info().await {
                        Ok(_) => {
                            info!("Stored token is valid");
                        }
                        Err(e) => {
                            info!("Stored token is invalid: {}, clearing...", e);
                            let mut client_lock = state.twitch_client.lock().await;
                            let device_id = client_lock.get_device_id().to_string();
                            *client_lock = TwitchClient::new(None, Some(device_id));

                            if let Ok(store) = handle.store("settings.bin") {
                                store.delete("access_token");
                                let _ = store.save();
                            }
                        }
                    }
                });
            }

            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
                loop {
                    interval.tick().await;
                    let state = handle.state::<AppState>();
                    let watch_data = {
                        let w = state.watch_state.lock().await;
                        w.as_ref().map(|w| (w.channel_login.clone(), w.channel_id.clone(), w.stream_id.clone(), w.user_id.clone()))
                    };
                    if let Some((channel_login, channel_id, stream_id, user_id)) = watch_data {
                        let client = state.twitch_client.lock().await.clone();
                        if client.is_authenticated() {
                            let _ = client.send_spade_event(&channel_login, &channel_id, &stream_id, &user_id).await;
                        }
                    }
                }
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_stream_url, get_vod_playback, connect_to_chat, disconnect_from_chat, send_chat_message,
            get_user_info, get_users_info, get_collaborations, get_self_info, get_followed_channels,
            get_channel_emotes, get_global_emotes, get_global_badges, get_channel_badges,
            get_twitch_global_emotes, get_twitch_channel_emotes,
            login, logout, is_logged_in, update_watch_state, set_access_token,
            search_channels, follow_channel, unfollow_channel, get_top_streams,
            show_main_window, open_popout, set_menu_language,
            emote_decoder::decode_emote
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if matches!(_event, tauri::RunEvent::Exit) {
                mac_update::install(_app);
            }
        });
}
