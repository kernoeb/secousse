//! The demo mode, for the README's pictures: `demo.json` in a scratch data
//! folder gives the account, the channels, their videos and their chat.

use std::collections::HashMap;
use std::sync::OnceLock;

use secousse_core::ChatMessage;
use secousse_core::model::{self, Channel, Me};
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Demo {
    viewer: serde_json::Value,
    /// As `get_user_info`'s `user`: the followed channels, all live.
    channels: Vec<serde_json::Value>,
    /// The live playlist of each login.
    pub videos: HashMap<String, String>,
    /// Oldest first.
    pub chat: Vec<ChatMessage>,
}

impl Demo {
    pub fn me(&self) -> Option<Me> {
        model::me(&serde_json::json!({ "viewer": self.viewer }))
    }

    pub fn channels(&self) -> Vec<Channel> {
        self.channels.iter().filter_map(model::channel).collect()
    }
}

/// None in normal use: only a folder set by `SECOUSSE_DATA_DIR` can have one.
pub fn get() -> Option<&'static Demo> {
    static DEMO: OnceLock<Option<Demo>> = OnceLock::new();
    DEMO.get_or_init(|| {
        if !secousse_core::scratch_profile() {
            return None;
        }
        let json = std::fs::read(secousse_core::data_dir().join("demo.json")).ok()?;
        serde_json::from_slice(&json).inspect_err(|e| log::warn!("demo.json: {e}")).ok()
    })
    .as_ref()
}
