//! What the UI shows, read from Twitch's JSON once so views never index it.

use serde_json::Value;

/// A channel, live or not, as the lists and the stream info show it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Channel {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub avatar: String,
    pub stream: Option<Stream>,
    /// Other streamers live in the same Stream Together session.
    pub guests: Vec<Guest>,
    /// The message pinned over its chat. Only `get_user_info` asks for it.
    pub pin: Option<Pin>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Pin {
    pub id: String,
    pub sender: String,
    pub text: String,
    /// Who pinned it.
    pub by: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Stream {
    pub id: String,
    pub title: String,
    pub viewers: u64,
    pub game: String,
    /// The thumbnail, on the browse page.
    pub preview: String,
    /// ISO 8601 start of the broadcast.
    pub started_at: String,
    /// The VOD being recorded, for rewind. None when the channel keeps none.
    pub archive_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Guest {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub avatar: String,
}

/// A past broadcast that its channel keeps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Video {
    pub id: String,
    pub title: String,
    pub game: String,
    /// The thumbnail. Empty when Twitch has none.
    pub preview: String,
    /// ISO 8601 start of the broadcast.
    pub started_at: String,
    /// Seconds.
    pub length: f64,
    pub views: u64,
}

/// The logged-in user.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Me {
    pub id: String,
    pub login: String,
    pub display_name: String,
    pub avatar: String,
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_owned()
}

fn game(v: &Value) -> String {
    let g = &v["game"];
    g["displayName"].as_str().or_else(|| g["name"].as_str()).unwrap_or_default().to_owned()
}

fn stream(v: &Value) -> Option<Stream> {
    if v.is_null() {
        return None;
    }
    Some(Stream {
        id: s(&v["id"]),
        title: s(&v["title"]),
        viewers: v["viewersCount"].as_u64().unwrap_or(0),
        game: game(v),
        preview: s(&v["previewImageURL"]),
        started_at: s(&v["createdAt"]),
        archive_id: v["archiveVideo"]["id"].as_str().map(str::to_owned),
    })
}

fn pin(user: &Value) -> Option<Pin> {
    let node = &user["channel"]["pinnedChatMessages"]["edges"][0]["node"];
    let message = &node["pinnedMessage"];
    Some(Pin {
        id: node["id"].as_str()?.to_owned(),
        sender: s(&message["sender"]["displayName"]),
        text: message["content"]["text"].as_str().filter(|t| !t.is_empty())?.to_owned(),
        by: s(&node["pinnedBy"]["displayName"]),
    })
}

fn guests(v: &Value) -> Vec<Guest> {
    v["collaboration"]["guests"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|g| Guest {
            id: s(&g["id"]),
            login: s(&g["login"]),
            display_name: s(&g["displayName"]),
            avatar: s(&g["profileImageURL"]),
        })
        .collect()
}

/// A GQL or Helix-shaped user: `get_user_info`'s `user`, a followed channel,
/// a search result.
#[must_use]
pub fn channel(user: &Value) -> Option<Channel> {
    let login = user["login"].as_str()?;
    Some(Channel {
        id: s(&user["id"]),
        login: login.to_owned(),
        display_name: user["displayName"].as_str().unwrap_or(login).to_owned(),
        avatar: s(&user["profileImageURL"]),
        stream: stream(&user["stream"]),
        guests: guests(user),
        pin: pin(user),
    })
}

/// `get_top_streams`: banned channels can come back with no broadcaster.
#[must_use]
pub fn top_streams(data: &Value) -> Vec<Channel> {
    data["streams"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let node = &e["node"];
            let b = &node["broadcaster"];
            let login = b["login"].as_str()?;
            Some(Channel {
                id: s(&b["id"]),
                login: login.to_owned(),
                display_name: b["displayName"].as_str().unwrap_or(login).to_owned(),
                avatar: s(&b["profileImageURL"]),
                stream: stream(node),
                guests: Vec::new(),
                pin: None,
            })
        })
        .collect()
}

#[must_use]
pub fn followed(data: &Value) -> Vec<Channel> {
    data["user"]["followedLiveUsers"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| channel(&e["node"]))
        .collect()
}

#[must_use]
pub fn search_results(data: &Value) -> Vec<Channel> {
    data["searchUsers"]["edges"].as_array().into_iter().flatten().filter_map(|e| channel(&e["node"])).collect()
}

/// `get_videos`, without the one being recorded: the live's rewind plays it.
#[must_use]
pub fn videos(data: &Value) -> Vec<Video> {
    data["user"]["videos"]["edges"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|e| &e["node"])
        .filter(|v| v["status"] != "RECORDING")
        .filter_map(|v| {
            Some(Video {
                id: v["id"].as_str()?.to_owned(),
                title: s(&v["title"]),
                game: game(v),
                preview: s(&v["previewThumbnailURL"]),
                started_at: s(&v["createdAt"]),
                length: v["lengthSeconds"].as_f64().unwrap_or(0.0),
                views: v["viewCount"].as_u64().unwrap_or(0),
            })
        })
        .collect()
}

#[must_use]
pub fn me(data: &Value) -> Option<Me> {
    let v = &data["viewer"];
    Some(Me {
        id: v["id"].as_str()?.to_owned(),
        login: s(&v["login"]),
        display_name: s(&v["displayName"]),
        avatar: s(&v["profileImageURL"]),
    })
}

/// Collaborations keyed by channel id, from `get_collaborations`.
#[must_use]
pub fn collaborations(data: &Value) -> Vec<(String, Vec<Guest>)> {
    data.as_object()
        .into_iter()
        .flatten()
        .map(|(id, c)| (id.clone(), guests(&serde_json::json!({ "collaboration": c }))))
        .filter(|(_, g)| !g.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn reads_top_streams_and_skips_missing_broadcasters() {
        let data = json!({"streams": {"edges": [
            {"node": {"id": "1", "title": "t", "viewersCount": 5, "game": {"displayName": "Chess"},
                "previewImageURL": "p", "broadcaster": {"id": "9", "login": "a", "displayName": "A", "profileImageURL": "i"}}},
            {"node": {"id": "2", "broadcaster": null}},
        ]}});
        let list = super::top_streams(&data);
        assert_eq!(list.len(), 1);
        let a = &list[0];
        assert_eq!((a.login.as_str(), a.display_name.as_str()), ("a", "A"));
        let st = a.stream.as_ref().unwrap();
        assert_eq!((st.viewers, st.game.as_str(), st.preview.as_str()), (5, "Chess", "p"));
    }

    #[test]
    fn reads_past_broadcasts_but_not_the_one_being_recorded() {
        let data = json!({"user": {"videos": {"edges": [
            {"node": {"id": "3", "status": "RECORDING", "lengthSeconds": 60}},
            {"node": {"id": "2", "status": "RECORDED", "title": "t", "createdAt": "2026-12-31T22:45:01Z", "lengthSeconds": 1819,
                "viewCount": 7, "previewThumbnailURL": "p", "game": {"displayName": "Chess"}}},
            {"node": {"id": "1", "status": "RECORDED", "title": null, "lengthSeconds": 5, "game": null}},
        ]}}});
        let list = super::videos(&data);
        assert_eq!(list.iter().map(|v| v.id.as_str()).collect::<Vec<_>>(), ["2", "1"]);
        let v = &list[0];
        assert_eq!((v.title.as_str(), v.game.as_str(), v.preview.as_str(), v.views), ("t", "Chess", "p", 7));
        assert!((v.length - 1819.0).abs() < f64::EPSILON);
        assert!(super::videos(&json!({"user": null})).is_empty());
    }

    #[test]
    fn reads_an_offline_user() {
        let c = super::channel(&json!({"id": "1", "login": "x", "displayName": "X", "stream": null})).unwrap();
        assert!(c.stream.is_none());
        assert!(c.pin.is_none());
    }

    #[test]
    fn reads_the_pinned_message() {
        let user = |edges| json!({"id": "1", "login": "x", "channel": {"pinnedChatMessages": {"edges": edges}}});
        let node = json!({"id": "p", "pinnedBy": {"displayName": "Mod"},
            "pinnedMessage": {"content": {"text": "hello"}, "sender": {"displayName": "Ann"}}});
        let pin = super::channel(&user(json!([{"node": node}]))).unwrap().pin.unwrap();
        assert_eq!((pin.id.as_str(), pin.sender.as_str(), pin.text.as_str(), pin.by.as_str()), ("p", "Ann", "hello", "Mod"));
        assert!(super::channel(&user(json!([]))).unwrap().pin.is_none());
    }
}
