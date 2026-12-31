//! Secousse's data, with no UI: Twitch's APIs, chat, emotes and login.
//!
//! Everything async runs on one tokio runtime of its own ([`runtime`]). The UI
//! starts work with [`spawn`] and gets the results back through channels.

pub mod auth;
pub mod chat;
pub mod emotes;
#[cfg(target_os = "macos")]
mod mac_login;
pub mod migrate;
pub mod model;
pub mod pictures;
pub mod twitch;
pub mod vod_chat;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tokio::sync::mpsc;

pub use chat::{ChatClear, ChatEvent, ChatMessage, ChatNotice, EmoteRange, ReplyParent};
pub use emotes::Emote;
pub use twitch::TwitchClient;

/// The app's id: its folder in Application Support and its keychain service.
/// The Tauri app's id: the native app replaces it in place and takes over
/// its data folder (see `migrate.rs`).
pub const APP_ID: &str = "com.kernoeb.secousse";

/// Android checks certificates through Java code we do not ship: there, the
/// app brings Mozilla's list, as the video's requests do everywhere.
pub(crate) fn http() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(target_os = "android")]
    let builder = builder.tls_certs_only(webpki_root_certs::TLS_SERVER_ROOT_CERTS.iter().filter_map(|c| reqwest::Certificate::from_der(c).ok()));
    builder
}

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        // reqwest brings rustls with aws-lc-rs and tungstenite with ring: with
        // both, rustls picks neither and the chat socket panics.
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("secousse-core")
            .enable_all()
            .build()
            .unwrap_or_else(|e| {
                log::error!("no tokio runtime: {e}");
                std::process::abort()
            })
    })
}

pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(future)
}

/// Points the app at another data folder, for tests and trial runs. It also
/// keeps the login out of the keychain: see [`scratch_profile`].
pub const DATA_DIR_VAR: &str = "SECOUSSE_DATA_DIR";

/// The app runs on a folder of its own, not the user's profile.
#[must_use]
pub fn scratch_profile() -> bool {
    std::env::var_os(DATA_DIR_VAR).is_some_and(|d| !d.is_empty())
}

static GIVEN_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Android's folder for the app, which only the system can tell.
pub fn set_data_dir(dir: PathBuf) {
    let _ = GIVEN_DIR.set(dir);
}

/// [`DATA_DIR_VAR`] when set, else `~/Library/Application Support/<APP_ID>`
/// on macOS and the platform's data folder elsewhere.
pub fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DATA_DIR_VAR).filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(dir) = GIVEN_DIR.get() {
        return dir.clone();
    }
    let home = std::env::var_os("HOME").map_or_default(PathBuf::from);
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or(home)
    } else {
        std::env::var_os("XDG_DATA_HOME").map_or_else(|| home.join(".local/share"), PathBuf::from)
    };
    base.join(APP_ID)
}

/// The id Twitch knows this install by. Requests without one get a pre-roll
/// ad, so it is kept on disk.
pub fn device_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        // SECOUSSE_FRESH_DEVICE: a new device each run, to get a pre-roll ad.
        if std::env::var_os("SECOUSSE_FRESH_DEVICE").is_some() {
            return random_id();
        }
        let file = data_dir().join("device_id");
        if let Ok(id) = std::fs::read_to_string(&file)
            && id.trim().len() == 32
        {
            return id.trim().to_owned();
        }
        let id = migrate::tauri_device_id().unwrap_or_else(random_id);
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&file, &id);
        id
    })
}

fn random_id() -> String {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    #[allow(clippy::cast_possible_truncation, reason = "only the low bits matter")]
    let nanos = t.as_nanos() as u64;
    format!("{nanos:016x}{:016x}", u64::from(std::process::id()).wrapping_mul(0x9e37_79b9_7f4a_7c15))
}

/// The Twitch client with the current login, shared by the whole app.
fn client_slot() -> &'static RwLock<TwitchClient> {
    static CLIENT: OnceLock<RwLock<TwitchClient>> = OnceLock::new();
    CLIENT.get_or_init(|| {
        migrate::take_tauri_login();
        RwLock::new(TwitchClient::new(auth::stored_token(), Some(device_id().to_owned())))
    })
}

/// A copy of the client: cheap, and it keeps the login it was taken with.
pub fn client() -> TwitchClient {
    client_slot().read().unwrap_or_else(PoisonError::into_inner).clone()
}

pub fn is_logged_in() -> bool {
    client_slot().read().unwrap_or_else(PoisonError::into_inner).is_authenticated()
}

/// Uses `token` from now on, or none, and keeps it in the keychain.
pub fn set_token(token: Option<String>) {
    auth::store_token(token.as_deref());
    *client_slot().write().unwrap_or_else(PoisonError::into_inner) =
        TwitchClient::new(token, Some(device_id().to_owned()));
    username().lock().unwrap_or_else(PoisonError::into_inner).take();
}

/// The logged-in user's login, once read: chat needs it to connect.
fn username() -> &'static Mutex<Option<String>> {
    static NAME: Mutex<Option<String>> = Mutex::new(None);
    &NAME
}

async fn login_name() -> Option<String> {
    if let Some(name) = username().lock().unwrap_or_else(PoisonError::into_inner).clone() {
        return Some(name);
    }
    let me = client().get_self_info().await.ok()?;
    let name = me["viewer"]["login"].as_str()?.to_owned();
    *username().lock().unwrap_or_else(PoisonError::into_inner) = Some(name.clone());
    Some(name)
}

/// One IRC connection per channel, shared by every view that shows it.
/// Subscribers are ids, not a count, so releasing twice cannot close a
/// connection another window still uses.
struct ChatEntry {
    sender: mpsc::Sender<chat::OutgoingMessage>,
    read_task: tokio::task::JoinHandle<()>,
    write_task: tokio::task::JoinHandle<()>,
    subscribers: HashSet<String>,
    /// Where its events go. Another view of the app needs a connection of its own.
    events: mpsc::UnboundedSender<ChatEvent>,
    /// An anonymous connection can read but not send: Twitch drops its
    /// messages without a notice, so a login must rebuild it.
    authenticated: bool,
}

impl ChatEntry {
    fn abort(&self) {
        self.read_task.abort();
        self.write_task.abort();
    }
}

fn chats() -> &'static tokio::sync::Mutex<HashMap<String, ChatEntry>> {
    static CHATS: OnceLock<tokio::sync::Mutex<HashMap<String, ChatEntry>>> = OnceLock::new();
    CHATS.get_or_init(Default::default)
}

/// Joins `channel`'s chat for `subscriber`, reusing a live connection. Its
/// events go to `events`, each tagged with its channel.
pub async fn join_chat(channel: &str, subscriber: &str, events: mpsc::UnboundedSender<ChatEvent>) -> anyhow::Result<()> {
    let channel = channel.trim().to_lowercase();
    let client = client();
    let authenticated = client.is_authenticated();
    // Held across the connect, so two views opening one channel at once
    // cannot each build a connection.
    let mut map = chats().lock().await;
    if let Some(entry) = map.get_mut(&channel)
        && !entry.read_task.is_finished()
        && entry.authenticated == authenticated
        && entry.events.same_channel(&events)
    {
        entry.subscribers.insert(subscriber.to_owned());
        return Ok(());
    }
    let mut subscribers = map.remove(&channel).map_or_default(|stale| {
        stale.abort();
        stale.subscribers
    });
    subscribers.insert(subscriber.to_owned());
    let connect = async {
        // Without the name the socket would be anonymous yet kept as logged in,
        // and Twitch drops its messages with no notice: fail, so the UI retries.
        let name = if authenticated {
            Some(login_name().await.ok_or_else(|| anyhow::anyhow!("cannot read the login name"))?)
        } else {
            None
        };
        chat::connect_chat(channel.clone(), events.clone(), client.access_token.clone(), name).await
    };
    // Bounded: the lock is held, and a hung handshake would freeze every chat.
    let c = tokio::time::timeout(Duration::from_secs(20), connect)
        .await
        .map_err(|_| anyhow::anyhow!("timed out joining #{channel}"))??;
    log::info!("chat: joined #{channel}");
    map.insert(channel, ChatEntry {
        sender: c.sender,
        read_task: c.read_task,
        write_task: c.write_task,
        subscribers,
        events,
        authenticated,
    });
    Ok(())
}

pub async fn leave_chat(channel: &str, subscriber: &str) {
    let channel = channel.trim().to_lowercase();
    let mut map = chats().lock().await;
    let Some(entry) = map.get_mut(&channel) else { return };
    entry.subscribers.remove(subscriber);
    if entry.subscribers.is_empty()
        && let Some(entry) = map.remove(&channel)
    {
        entry.abort();
        log::info!("chat: left #{channel}");
    }
}

/// Drops every subscriber whose id starts with `prefix`: a closed window's.
pub async fn leave_all_chats(prefix: &str) {
    let mut map = chats().lock().await;
    map.retain(|_, entry| {
        entry.subscribers.retain(|s| !s.starts_with(prefix));
        if entry.subscribers.is_empty() {
            entry.abort();
        }
        !entry.subscribers.is_empty()
    });
}

pub async fn send_chat(channel: &str, text: &str, reply: Option<ReplyParent>) -> anyhow::Result<()> {
    let channel = channel.trim().to_lowercase();
    // A line break ends an IRC command: the next line would go out raw.
    let text = text.replace(['\r', '\n'], " ");
    let sender = chats()
        .lock()
        .await
        .get(&channel)
        .map(|e| e.sender.clone())
        .ok_or_else(|| anyhow::anyhow!("not connected to #{channel}"))?;
    sender.send(chat::OutgoingMessage { text, reply }).await?;
    Ok(())
}
