//! The chat Twitch keeps with a VOD, read by position in the video.

use serde_json::Value;

use crate::chat::{ChatMessage, EmoteRange};

#[derive(Debug, Clone)]
pub struct VodMessage {
    /// Seconds from the VOD's start.
    pub offset: i64,
    /// When it was sent, ISO 8601.
    pub sent_at: String,
    pub message: ChatMessage,
}

#[derive(Debug, Clone, Default)]
pub struct VodChatPage {
    pub messages: Vec<VodMessage>,
    /// Later messages exist already.
    pub more: bool,
}

/// Twitch gives neither the replied message nor `/me` here: a reply keeps its
/// `@name`, as plain text.
pub(crate) fn page(comments: &Value) -> VodChatPage {
    let messages = comments["edges"].as_array().into_iter().flatten().filter_map(|e| message(&e["node"])).collect();
    VodChatPage { messages, more: comments["pageInfo"]["hasNextPage"].as_bool().unwrap_or(false) }
}

fn message(node: &Value) -> Option<VodMessage> {
    let s = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let mut text = String::new();
    let mut emotes = Vec::new();
    let mut at = 0;
    for f in node["message"]["fragments"].as_array().into_iter().flatten() {
        let part = f["text"].as_str().unwrap_or_default();
        let len = part.chars().count();
        if let Some(id) = f["emote"]["emoteID"].as_str().filter(|_| len > 0) {
            emotes.push(EmoteRange { id: id.to_owned(), start: at, end: at + len - 1 });
        }
        text.push_str(part);
        at += len;
    }
    // A deleted account has no commenter.
    let from = &node["commenter"];
    let login = s(&from["login"]);
    Some(VodMessage {
        offset: node["contentOffsetSeconds"].as_i64()?,
        sent_at: s(&node["createdAt"]),
        message: ChatMessage {
            id: node["id"].as_str()?.to_owned(),
            user: from["displayName"].as_str().filter(|n| !n.is_empty()).map_or_else(|| if login.is_empty() { "Unknown".to_owned() } else { login.clone() }, str::to_owned),
            login,
            user_id: s(&from["id"]),
            message: text,
            action: false,
            color: node["message"]["userColor"].as_str().map(str::to_owned),
            badges: node["message"]["userBadges"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| Some((b["setID"].as_str().filter(|x| !x.is_empty())?.to_owned(), s(&b["version"]))))
                .collect(),
            emotes,
            reply: None,
            channel: String::new(),
        },
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reads_a_page() {
        let page = super::page(&json!({"pageInfo": {"hasNextPage": true}, "edges": [
            {"node": {"id": "a", "contentOffsetSeconds": 12, "createdAt": "2026-12-30T21:55:22.878Z",
                "commenter": {"id": "7", "login": "ann", "displayName": "Ann"},
                "message": {"userColor": "#8A2BE2", "userBadges": [{"setID": "subscriber", "version": "6"}],
                    "fragments": [{"text": "hé ", "emote": null}, {"text": "Kappa", "emote": {"emoteID": "25"}}]}}},
            {"node": {"id": "b", "contentOffsetSeconds": 13, "commenter": null, "message": {"userColor": null, "fragments": [{"text": "x"}]}}},
        ]}));
        assert!(page.more);
        let m = &page.messages[0];
        assert_eq!((m.offset, m.message.user.as_str(), m.message.message.as_str()), (12, "Ann", "hé Kappa"));
        let e = &m.message.emotes[0];
        assert_eq!((e.id.as_str(), e.start, e.end), ("25", 3, 7));
        assert_eq!(m.message.badges, [("subscriber".to_owned(), "6".to_owned())]);
        assert_eq!(page.messages[1].message.user, "Unknown");
    }
}
