use anyhow::Result;
use log::info;
use reqwest::header::{ACCEPT, AUTHORIZATION, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

// Twitch internal GQL client ID (required for GQL API access - custom client IDs don't work)
pub const GQL_CLIENT_ID: &str = "kd1unb4b3q4t58fwlpcbzcbnm76a8fp";
// Secousse app Client ID - used for OAuth and Helix API
// Redirect URI: http://localhost:17563
pub const CLIENT_ID: &str = "jm293pd1wulfgmdfb8lsw2nkjp2717";
pub const HELIX_API_URL: &str = "https://api.twitch.tv/helix";
pub const GQL_URL: &str = "https://gql.twitch.tv/gql";
pub const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Debug, Serialize, Deserialize)]
pub struct GQLResponse<T> {
    pub data: Option<T>,
    pub errors: Option<Vec<GQLError>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct GQLError {
    pub message: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct PlaybackAccessTokenResponse {
    #[serde(rename = "streamPlaybackAccessToken")]
    pub stream_playback_access_token: Option<AccessToken>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct AccessToken {
    pub signature: String,
    pub value: String,
}

#[derive(Clone)]
pub struct TwitchClient {
    pub client: reqwest::Client,
    pub access_token: Option<String>,
    device_id: String,
}

/// The most pages of 100 followed lives read at once.
const FOLLOWED_PAGES: usize = 10;

/// Stream Together session of a user, read anonymously. `sharedChatSession` needs a login.
const COLLAB_FIELDS: &str = r"
    channel {
        collaboration {
            collaborators {
                status
                user { id login displayName profileImageURL(width: 70) stream { id } }
            }
        }
    }
";

/// Turn a user's `COLLAB_FIELDS` into `{ guests }`, the other live streamers, or null.
fn collaboration(user: &serde_json::Value) -> serde_json::Value {
    let self_id = user["id"].as_str();
    // Twitch hides members who left or who are not live, so we do too.
    let guests: Vec<serde_json::Value> = user["channel"]["collaboration"]["collaborators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["status"] == "ACTIVE")
        .map(|c| &c["user"])
        .filter(|u| !u["stream"].is_null() && u["id"].as_str() != self_id)
        .map(|u| {
            serde_json::json!({
                "id": u["id"],
                "login": u["login"],
                "displayName": u["displayName"],
                "profileImageURL": u["profileImageURL"],
            })
        })
        .collect();
    if guests.is_empty() { serde_json::Value::Null } else { serde_json::json!({ "guests": guests }) }
}

/// Sub-only VODs still return a token, but one that usher refuses.
fn token_forbidden(value: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(value).is_ok_and(|v| v["authorization"]["forbidden"] == true)
}

fn vod_usher_url(vod_id: &str, token: &AccessToken) -> String {
    format!("https://usher.ttvnw.net/vod/{}.m3u8?allow_source=true&sig={}&token={}", urlencoding::encode(vod_id), token.signature, urlencoding::encode(&token.value))
}

/// Where Twitch's page sends its events, from its settings file.
fn report_url(settings: &str) -> Option<&str> {
    ["\"beacon_url\":\"", "\"spade_url\":\""].iter().find_map(|key| {
        let url = settings.split_once(key)?.1.split_once('"')?.0;
        url.starts_with("https://").then_some(url)
    })
}

impl TwitchClient {
    #[must_use]
    pub fn new(access_token: Option<String>, device_id: Option<String>) -> Self {
        let device_id = device_id.unwrap_or_else(|| Uuid::new_v4().simple().to_string());

        // Only a broken TLS setup fails here: the default client then still works.
        let client = crate::http().user_agent(CHROME_UA).tcp_nodelay(true).build().unwrap_or_default();

        Self { client, access_token, device_id }
    }

    /// Headers for GQL requests (uses Twitch's internal client ID - required for GQL access)
    fn gql_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("Client-Id", HeaderValue::from_static(GQL_CLIENT_ID));
        if let Ok(id) = HeaderValue::from_str(&self.device_id) {
            headers.insert("X-Device-Id", id);
        }
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        headers.insert("Origin", HeaderValue::from_static("https://www.twitch.tv"));
        headers.insert("Referer", HeaderValue::from_static("https://www.twitch.tv/"));
        // Note: GQL requests are unauthenticated - tokens from our CLIENT_ID don't work with GQL_CLIENT_ID
        headers
    }

    /// Headers for Helix API requests
    fn helix_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("Client-Id", HeaderValue::from_static(CLIENT_ID));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));

        if let Some(token) = &self.access_token
            && let Ok(val) = HeaderValue::from_str(&format!("Bearer {token}"))
        {
            headers.insert(AUTHORIZATION, val);
        }
        headers
    }

    pub async fn get_playback_access_token(&self, login: &str) -> Result<AccessToken> {
        let payload = serde_json::json!({
            "operationName": "PlaybackAccessToken",
            "variables": {
                "isLive": true,
                "login": login,
                "isVod": false,
                "vodID": "",
                "platform": "web",
                "playerType": "site"
            },
            "extensions": {
                "persistedQuery": {
                    "version": 1,
                    "sha256Hash": "ed230aa1e33e07eebb8928504583da78a5173989fadfb1ac94be06a04f3cdbe9"
                }
            }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<PlaybackAccessTokenResponse>>().await?;
        if let Some(data) = gql_res.data
            && let Some(token) = data.stream_playback_access_token
        {
            return Ok(token);
        }
        Err(anyhow::anyhow!("GQL Error: {:?}", gql_res.errors))
    }

    pub async fn get_user_info(&self, login: &str) -> Result<serde_json::Value> {
        let query = r"
            query GetUser($login: String!) {
                user(login: $login) {
                    id
                    login
                    displayName
                    profileImageURL(width: 300)
                    stream {
                        id
                        title
                        viewersCount
                        createdAt
                        archiveVideo { id }
                        game {
                            id
                            displayName
                        }
                    }
                    channel {
                        pinnedChatMessages(first: 1) {
                            edges {
                                node {
                                    id
                                    pinnedBy { displayName }
                                    pinnedMessage {
                                        content { text }
                                        sender { displayName }
                                    }
                                }
                            }
                        }
                    }
                    COLLAB_FIELDS
                }
            }
        "
        .replace("COLLAB_FIELDS", COLLAB_FIELDS);

        let payload = serde_json::json!({
            "query": query,
            "variables": { "login": login }
        });

        let res = self
            .client
            .post(GQL_URL)
            .headers(self.gql_headers())
            // The poller waits for this answer before it schedules the next one.
            .timeout(std::time::Duration::from_secs(15))
            .json(&payload)
            .send()
            .await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        let Some(mut data) = gql_res.data.filter(|d| !d["user"].is_null()) else {
            return Err(anyhow::anyhow!("User not found: {:?}", gql_res.errors));
        };
        let together = collaboration(&data["user"]);
        if let Some(user) = data.get_mut("user").and_then(serde_json::Value::as_object_mut) {
            user.insert("collaboration".to_owned(), together);
        }
        Ok(data)
    }

    pub async fn get_users_info(&self, logins: Vec<String>) -> Result<serde_json::Value> {
        let query = r"
            query GetUsers($logins: [String!]) {
                users(logins: $logins) {
                    id
                    login
                    displayName
                    profileImageURL(width: 70)
                    stream {
                        viewersCount
                        game {
                            name
                        }
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": query,
            "variables": { "logins": logins }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(data) = gql_res.data {
            return Ok(data);
        }
        Err(anyhow::anyhow!("GQL Error: {:?}", gql_res.errors))
    }

    /// Map each channel in a Stream Together session to the other streamers in it.
    /// Channels not in a session are left out. One request covers every id.
    pub async fn get_collaborations(&self, channel_ids: Vec<String>) -> Result<serde_json::Value> {
        let query = r"
            query GetCollaborations($ids: [ID!]) {
                users(ids: $ids) {
                    id
                    COLLAB_FIELDS
                }
            }
        "
        .replace("COLLAB_FIELDS", COLLAB_FIELDS);

        let payload = serde_json::json!({
            "query": query,
            "variables": { "ids": channel_ids }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        let Some(data) = gql_res.data else {
            return Err(anyhow::anyhow!("GQL Error: {:?}", gql_res.errors));
        };

        let mut out = serde_json::Map::new();
        for user in data["users"].as_array().into_iter().flatten() {
            let (Some(id), collab) = (user["id"].as_str(), collaboration(user)) else { continue };
            if !collab.is_null() {
                out.insert(id.to_string(), collab);
            }
        }
        Ok(serde_json::Value::Object(out))
    }

    /// Get current user info using Helix API (requires authentication)
    pub async fn get_self_info(&self) -> Result<serde_json::Value> {
        let url = format!("{HELIX_API_URL}/users");

        let res = self.client.get(&url).headers(self.helix_headers()).send().await?;

        let status = res.status();
        if !status.is_success() {
            let body = res.text().await?;
            return Err(anyhow::anyhow!("Helix API error {status}: {body}"));
        }

        let data: serde_json::Value = res.json().await?;

        // Transform Helix response to match expected format
        if let Some(users) = data.get("data").and_then(|d| d.as_array())
            && let Some(user) = users.first()
        {
            return Ok(serde_json::json!({
                "viewer": {
                    "id": user.get("id"),
                    "login": user.get("login"),
                    "displayName": user.get("display_name"),
                    "profileImageURL": user.get("profile_image_url")
                }
            }));
        }
        Err(anyhow::anyhow!("No user data returned"))
    }

    /// Get followed live channels using Helix API (requires authentication)
    pub async fn get_followed_channels(&self, user_id: &str) -> Result<serde_json::Value> {
        // First get followed streams. The most watched come first: a live that
        // just began is on the last page.
        let mut streams = Vec::new();
        let mut cursor = String::new();
        for _ in 0..FOLLOWED_PAGES {
            let mut url = format!("{HELIX_API_URL}/streams/followed?user_id={user_id}&first=100");
            if !cursor.is_empty() {
                url = format!("{url}&after={}", urlencoding::encode(&cursor));
            }

            let res = self.client.get(&url).headers(self.helix_headers()).send().await?;

            let status = res.status();
            if !status.is_success() {
                let body = res.text().await?;
                return Err(anyhow::anyhow!("Helix API error {status}: {body}"));
            }

            let page: serde_json::Value = res.json().await?;
            streams.extend(page["data"].as_array().into_iter().flatten().cloned());
            page["pagination"]["cursor"].as_str().unwrap_or_default().clone_into(&mut cursor);
            if cursor.is_empty() {
                break;
            }
        }
        // The pages move while they are read: a stream can be on two.
        let mut seen = std::collections::HashSet::new();
        streams.retain(|s| seen.insert(s["user_id"].as_str().map(str::to_owned)));

        // Transform Helix response to match GQL format expected by frontend
        let mut edges = Vec::new();

        for stream in &streams {
            let node = serde_json::json!({
                "id": stream.get("user_id"),
                "login": stream.get("user_login"),
                "displayName": stream.get("user_name"),
                "profileImageURL": stream.get("thumbnail_url").and_then(|t| t.as_str())
                    .map_or_default(|t| t.replace("{width}", "70").replace("{height}", "70")),
                "stream": {
                    "id": stream.get("id"),
                    "title": stream.get("title"),
                    "viewersCount": stream.get("viewer_count"),
                    "createdAt": stream.get("started_at"),
                    "previewImageURL": stream.get("thumbnail_url").and_then(|t| t.as_str())
                        .map_or_default(|t| t.replace("{width}", "960").replace("{height}", "540")),
                    "game": {
                        "id": stream.get("game_id"),
                        "displayName": stream.get("game_name"),
                        "name": stream.get("game_name")
                    }
                }
            });
            edges.push(serde_json::json!({ "node": node }));
        }

        // Now fetch profile images for all users
        if !edges.is_empty() {
            let user_ids: Vec<String> =
                edges.iter().filter_map(|e| e.get("node").and_then(|n| n.get("id")).and_then(|id| id.as_str()).map(ToString::to_string)).collect();

            // Helix takes 100 users at most.
            for user_ids in user_ids.chunks(100) {
                let user_query = user_ids.iter().map(|id| format!("id={id}")).collect::<Vec<_>>().join("&");
                let users_url = format!("{HELIX_API_URL}/users?{user_query}");

                if let Ok(users_res) = self.client.get(&users_url).headers(self.helix_headers()).send().await
                    && let Ok(users_data) = users_res.json::<serde_json::Value>().await
                    && let Some(users) = users_data.get("data").and_then(|d| d.as_array())
                {
                    for edge in &mut edges {
                        if let Some(node) = edge.get_mut("node")
                            && let Some(node_id) = node.get("id").and_then(|id| id.as_str())
                            && let Some(user) = users.iter().find(|u| u.get("id").and_then(|id| id.as_str()) == Some(node_id))
                            && let Some(obj) = node.as_object_mut()
                        {
                            obj.insert("profileImageURL".to_string(), user.get("profile_image_url").cloned().unwrap_or(serde_json::Value::Null));
                        }
                    }
                }
            }
        }

        Ok(serde_json::json!({
            "user": {
                "followedLiveUsers": {
                    "edges": edges
                }
            }
        }))
    }

    /// The chat of a VOD around `offset` seconds: about 60 messages, the first
    /// ones a little before it. By offset, as Twitch can refuse its cursors
    /// ("failed integrity check").
    pub async fn get_vod_chat(&self, vod_id: &str, offset: i64) -> Result<crate::vod_chat::VodChatPage> {
        let query = r"
            query VodChat($id: ID!, $offset: Int) {
                video(id: $id) {
                    comments(contentOffsetSeconds: $offset) {
                        edges {
                            node {
                                id
                                contentOffsetSeconds
                                createdAt
                                commenter { id login displayName }
                                message {
                                    userColor
                                    userBadges { setID version }
                                    fragments { text emote { emoteID } }
                                }
                            }
                        }
                        pageInfo { hasNextPage }
                    }
                }
            }
        ";
        let payload = serde_json::json!({ "query": query, "variables": { "id": vod_id, "offset": offset } });

        let res = self
            .client
            .post(GQL_URL)
            .headers(self.gql_headers())
            // The next page waits for this one.
            .timeout(std::time::Duration::from_secs(15))
            .json(&payload)
            .send()
            .await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        let comments = gql_res.data.map(|d| d["video"]["comments"].clone()).unwrap_or_default();
        if comments.is_null() {
            return Err(anyhow::anyhow!("No VOD chat: {:?}", gql_res.errors));
        }
        Ok(crate::vod_chat::page(&comments))
    }

    /// The past broadcasts a channel keeps, newest first. Twitch deletes them
    /// after two months at most: one page holds them all, or nearly.
    pub async fn get_videos(&self, login: &str) -> Result<serde_json::Value> {
        let query = r"
            query Videos($login: String!) {
                user(login: $login) {
                    videos(first: 100, type: ARCHIVE, sort: TIME) {
                        edges {
                            node {
                                id
                                title
                                status
                                createdAt
                                lengthSeconds
                                viewCount
                                previewThumbnailURL(width: 320, height: 180)
                                game { displayName }
                            }
                        }
                    }
                }
            }
        ";
        let payload = serde_json::json!({ "query": query, "variables": { "login": login } });

        let res = self
            .client
            .post(GQL_URL)
            .headers(self.gql_headers())
            .timeout(std::time::Duration::from_secs(15))
            .json(&payload)
            .send()
            .await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        gql_res.data.filter(|d| !d["user"]["videos"].is_null()).ok_or_else(|| anyhow::anyhow!("No videos: {:?}", gql_res.errors))
    }

    /// Usher URL and current length of a VOD. One request carries both the
    /// token and the length, so a rewind costs a single round trip.
    pub async fn get_vod_playback(&self, vod_id: &str) -> Result<serde_json::Value> {
        let query = r#"
            query VodPlayback($id: ID!) {
                video(id: $id) { lengthSeconds }
                videoPlaybackAccessToken(id: $id, params: {platform: "web", playerBackend: "mediaplayer", playerType: "site"}) {
                    value
                    signature
                }
            }
        "#;
        let payload = serde_json::json!({ "query": query, "variables": { "id": vod_id } });

        let res = self
            .client
            .post(GQL_URL)
            .headers(self.gql_headers())
            // No seek tries again before this answer.
            .timeout(std::time::Duration::from_secs(15))
            .json(&payload)
            .send()
            .await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        let data = gql_res.data.unwrap_or_default();
        let token: AccessToken = serde_json::from_value(data["videoPlaybackAccessToken"].clone()).map_err(|_| anyhow::anyhow!("No VOD token: {:?}", gql_res.errors))?;
        if token_forbidden(&token.value) {
            return Err(anyhow::anyhow!("VOD {vod_id} is restricted"));
        }
        Ok(serde_json::json!({
            "url": vod_usher_url(vod_id, &token),
            "lengthSeconds": data["video"]["lengthSeconds"].as_f64().unwrap_or(0.0),
        }))
    }

    #[must_use]
    pub fn get_usher_url(&self, login: &str, token: &AccessToken) -> String {
        let p: u32 = rand::random_range(0..9_999_999);

        format!(
            "https://usher.ttvnw.net/api/v2/channel/hls/{}.m3u8?allow_source=true&allow_audio_only=true&fast_bread=true&p={}&sig={}&token={}",
            login,
            p,
            token.signature,
            urlencoding::encode(&token.value)
        )
    }

    /// Get Twitch global emotes (LUL, Kappa, etc.)
    pub async fn get_twitch_global_emotes(&self) -> Result<serde_json::Value> {
        let url = format!("{HELIX_API_URL}/chat/emotes/global");

        let res = self.client.get(&url).headers(self.helix_headers()).send().await?;

        let status = res.status();
        if !status.is_success() {
            let body = res.text().await?;
            return Err(anyhow::anyhow!("Helix API error {status}: {body}"));
        }

        let data: serde_json::Value = res.json().await?;
        Ok(data)
    }

    /// Get Twitch channel emotes (subscriber emotes)
    pub async fn get_twitch_channel_emotes(&self, channel_id: &str) -> Result<serde_json::Value> {
        let url = format!("{HELIX_API_URL}/chat/emotes?broadcaster_id={channel_id}");

        let res = self.client.get(&url).headers(self.helix_headers()).send().await?;

        let status = res.status();
        if !status.is_success() {
            let body = res.text().await?;
            return Err(anyhow::anyhow!("Helix API error {status}: {body}"));
        }

        let data: serde_json::Value = res.json().await?;
        Ok(data)
    }

    pub async fn get_global_badges(&self) -> Result<serde_json::Value> {
        let query = r"
            query Badges {
                badges {
                    imageURL(size: DOUBLE)
                    setID
                    title
                    version
                }
            }
        ";

        let payload = serde_json::json!({
            "query": query,
            "variables": {}
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(data) = gql_res.data {
            return Ok(data);
        }
        Err(anyhow::anyhow!("GQL Error: {:?}", gql_res.errors))
    }

    pub async fn get_channel_badges(&self, channel_id: &str) -> Result<serde_json::Value> {
        let query = r"
            query UserBadges($id: ID) {
                user(id: $id, lookupType: ALL) {
                    broadcastBadges {
                        imageURL(size: DOUBLE)
                        setID
                        title
                        version
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": query,
            "variables": { "id": channel_id }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(data) = gql_res.data
            && !data["user"].is_null()
        {
            return Ok(data);
        }
        Err(anyhow::anyhow!("Channel badges unavailable: {:?}", gql_res.errors))
    }

    pub async fn send_spade_event(&self, channel_login: &str, channel_id: &str, stream_id: &str, user_id: &str) -> Result<()> {
        let url = format!("https://www.twitch.tv/{channel_login}");
        let res = self.client.get(&url).send().await?.text().await?;

        let settings_re = regex::Regex::new(r"https://[\w.]+/config/settings\..+?\.js")?;
        let settings_url = settings_re.find(&res).ok_or_else(|| anyhow::anyhow!("no settings file in the channel's page"))?;
        let settings = self.client.get(settings_url.as_str()).send().await?.text().await?;
        let report_url = report_url(&settings).ok_or_else(|| anyhow::anyhow!("no report address in Twitch's settings"))?;

        let body = serde_json::json!({
            "event": "minute-watched",
            "properties": {
                "channel_id": channel_id,
                "broadcast_id": stream_id,
                "player": "site",
                "user_id": user_id.parse::<u64>().unwrap_or(0)
            }
        })
        .to_string();
        let data = base64::Engine::encode(&base64::prelude::BASE64_STANDARD, body);
        let form = format!("data={}", urlencoding::encode(&data));
        let post = self.client.post(report_url).header("Content-Type", "application/x-www-form-urlencoded").body(form);
        post.send().await?.error_for_status()?;

        info!("Sent Spade minute-watched event for {channel_login}");
        Ok(())
    }

    #[must_use]
    pub fn get_device_id(&self) -> &str {
        &self.device_id
    }

    #[must_use]
    pub fn is_authenticated(&self) -> bool {
        self.access_token.is_some()
    }

    pub async fn search_channels(&self, query: &str) -> Result<serde_json::Value> {
        let gql_query = r"
            query SearchChannels($query: String!, $first: Int) {
                searchUsers(userQuery: $query, first: $first) {
                    edges {
                        node {
                            id
                            login
                            displayName
                            profileImageURL(width: 70)
                            stream {
                                id
                                viewersCount
                                game {
                                    displayName
                                }
                            }
                        }
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": gql_query,
            "variables": { "query": query, "first": 20 }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(data) = gql_res.data {
            return Ok(data);
        }
        Err(anyhow::anyhow!("Search error: {:?}", gql_res.errors))
    }

    /// Follow a user using GQL mutation (Helix API removed follow endpoints in 2023)
    pub async fn follow_user(&self, _from_user_id: &str, to_user_id: &str) -> Result<()> {
        let gql_query = r"
            mutation FollowButton_FollowUser($input: FollowUserInput!) {
                followUser(input: $input) {
                    follow {
                        disableNotifications
                        user {
                            id
                            displayName
                        }
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": gql_query,
            "variables": {
                "input": {
                    "targetID": to_user_id,
                    "disableNotifications": false
                }
            }
        });

        // GQL mutations require authentication via the integrity token flow
        // We need to use authenticated GQL headers
        let mut headers = self.gql_headers();
        if let Some(token) = &self.access_token
            && let Ok(val) = HeaderValue::from_str(&format!("OAuth {token}"))
        {
            headers.insert(AUTHORIZATION, val);
        }

        let res = self.client.post(GQL_URL).headers(headers).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(errors) = gql_res.errors {
            return Err(anyhow::anyhow!("Follow error: {errors:?}"));
        }
        Ok(())
    }

    /// Unfollow a user using GQL mutation
    pub async fn unfollow_user(&self, _from_user_id: &str, to_user_id: &str) -> Result<()> {
        let gql_query = r"
            mutation FollowButton_UnfollowUser($input: UnfollowUserInput!) {
                unfollowUser(input: $input) {
                    follow {
                        user {
                            id
                            displayName
                        }
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": gql_query,
            "variables": {
                "input": {
                    "targetID": to_user_id
                }
            }
        });

        // GQL mutations require authentication
        let mut headers = self.gql_headers();
        if let Some(token) = &self.access_token
            && let Ok(val) = HeaderValue::from_str(&format!("OAuth {token}"))
        {
            headers.insert(AUTHORIZATION, val);
        }

        let res = self.client.post(GQL_URL).headers(headers).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(errors) = gql_res.errors {
            return Err(anyhow::anyhow!("Unfollow error: {errors:?}"));
        }
        Ok(())
    }

    /// Check if user follows a channel using Helix API
    pub async fn check_follow_status(&self, from_user_id: &str, to_user_id: &str) -> Result<bool> {
        let url = format!("{HELIX_API_URL}/channels/followed?user_id={from_user_id}&broadcaster_id={to_user_id}");

        let res = self.client.get(&url).headers(self.helix_headers()).send().await?;

        let status = res.status();
        if !status.is_success() {
            return Ok(false);
        }

        let data: serde_json::Value = res.json().await?;
        // If data array is non-empty, user is following
        Ok(data.get("data").and_then(|d| d.as_array()).is_some_and(|a| !a.is_empty()))
    }

    /// Get top live streams using GQL
    pub async fn get_top_streams(&self, limit: u32) -> Result<serde_json::Value> {
        let query = r"
            query GetTopStreams($first: Int) {
                streams(first: $first) {
                    edges {
                        node {
                            id
                            broadcaster {
                                id
                                login
                                displayName
                                profileImageURL(width: 70)
                            }
                            viewersCount
                            title
                            game {
                                id
                                displayName
                                name
                            }
                            previewImageURL(width: 960, height: 540)
                        }
                    }
                }
            }
        ";

        let payload = serde_json::json!({
            "query": query,
            "variables": { "first": limit }
        });

        let res = self.client.post(GQL_URL).headers(self.gql_headers()).json(&payload).send().await?;

        let gql_res = res.json::<GQLResponse<serde_json::Value>>().await?;
        if let Some(data) = gql_res.data {
            return Ok(data);
        }
        Err(anyhow::anyhow!("GQL Error: {:?}", gql_res.errors))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_report_address() {
        let settings = r#"{"beacon_url":"https://beacon.twitch.tv/track","spade_url":"https://spade.twitch.tv/track","use_beacon_url":true}"#;
        assert_eq!(report_url(settings), Some("https://beacon.twitch.tv/track"));
        assert_eq!(report_url(r#"{"spade_url":"https://spade.twitch.tv/track"}"#), Some("https://spade.twitch.tv/track"));
        assert_eq!(report_url(r#"{"use_beacon_url":true}"#), None);
    }

    #[test]
    fn forbidden_token_is_detected() {
        assert!(token_forbidden(r#"{"authorization":{"forbidden":true,"reason":"sub only"}}"#));
        assert!(!token_forbidden(r#"{"authorization":{"forbidden":false,"reason":""}}"#));
        assert!(!token_forbidden("not json"));
    }

    #[test]
    fn vod_url_encodes_the_token() {
        let token = AccessToken { signature: "abc".into(), value: r#"{"vod_id":1}"#.into() };
        assert_eq!(vod_usher_url("42", &token), "https://usher.ttvnw.net/vod/42.m3u8?allow_source=true&sig=abc&token=%7B%22vod_id%22%3A1%7D");
    }
}
