use super::super::{
    config::HubConfig,
    guild_check::{GuildChecker, NamedId},
    store::UserRow,
};
use super::*;
use axum::{Router, body::Bytes, extract::Path, routing::post};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

const PROFILE: &str = "6F3A2B1C-0D4E-4F5A-8B9C-1D2E3F4A5B6C";

#[derive(Default)]
struct Posts {
    by_channel: HashMap<i64, Vec<String>>,
    /// Channels the fake Discord refuses.
    failing: Vec<i64>,
}

struct Checker;
#[async_trait::async_trait]
impl GuildChecker for Checker {
    async fn bot_in_guild(&self, _: u64) -> bool {
        true
    }
    async fn user_can_manage(&self, _: u64, _: u64) -> bool {
        true
    }
    async fn channel_in_guild(&self, _: u64, _: u64) -> bool {
        true
    }
    async fn guild_channels(&self, _: u64) -> Vec<NamedId> {
        vec![]
    }
    async fn guild_roles(&self, _: u64) -> Vec<NamedId> {
        vec![]
    }
}

struct Harness {
    state: HubState,
    base: String,
    device: i64,
    installation: Uuid,
    credential: String,
    posts: Arc<Mutex<Posts>>,
}

/// Owner 1 has telescope "UC131" paired from PROFILE with channel 300 in
/// server 10 and channel 400 in server 20. PSF Guard is attached to server
/// 10 only and has its own channel 100 there.
async fn harness() -> Harness {
    let posts = Arc::new(Mutex::new(Posts::default()));
    async fn record(
        State(posts): State<Arc<Mutex<Posts>>>,
        Path(channel): Path<i64>,
        body: Bytes,
    ) -> StatusCode {
        let mut posts = posts.lock().unwrap();
        if posts.failing.contains(&channel) {
            return StatusCode::INTERNAL_SERVER_ERROR;
        }
        posts
            .by_channel
            .entry(channel)
            .or_default()
            .push(String::from_utf8_lossy(&body).into_owned());
        StatusCode::OK
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let discord = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new()
        .route("/api/v10/channels/{channel}/messages", post(record))
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024 * 1024))
        .with_state(posts.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let db = Db::open_in_memory().unwrap();
    db.upsert_user(&UserRow {
        discord_user_id: 1,
        username: "Owner".into(),
        email: None,
        email_verified: false,
        avatar_url: None,
    })
    .unwrap();
    db.register_guild(10, "Observatory", 1).unwrap();
    db.register_guild(20, "Friends", 1).unwrap();
    let telescope = db.create_telescope(1, "UC131").unwrap();
    db.attach_telescope(telescope.id, 10, true, 1).unwrap();
    db.attach_telescope(telescope.id, 20, false, 1).unwrap();
    db.add_channel_route(telescope.id, 10, 300, "uc131", "Observatory", 1)
        .unwrap();
    db.add_channel_route(telescope.id, 20, 400, "uc131", "Friends", 1)
        .unwrap();
    db.create_rig_credential(telescope.id, "node", &format!("{{{PROFILE}}}"))
        .unwrap();
    let device = db.create_device(1, "Guard", DeviceKind::PsfGuard).unwrap();
    db.attach_device(device.id, 10, 1).unwrap();
    db.add_device_channel(device.id, 10, 100, "alerts").unwrap();
    let installation = Uuid::new_v4();
    let token = db.issue_device_token(device.id).unwrap();
    let (_, credential) = db
        .pair_device(&token, installation, DeviceKind::PsfGuard)
        .unwrap()
        .unwrap();

    let mut config = HubConfig::default();
    config.discord.base_url = discord;
    config.discord.bot_token = "mock-token".into();
    config.session.signing_key = "test-signing-key-at-least-thirty-two-characters".into();
    let state = HubState::build(config, db, Some(Arc::new(Checker))).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let app = super::super::server::router(state.clone());
    tokio::spawn(async move {
        axum::serve(
            listener,
            app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .await
        .unwrap()
    });
    Harness {
        state,
        base,
        device: device.id,
        installation,
        credential,
        posts,
    }
}

fn alert(profile: Option<&str>) -> serde_json::Value {
    json!({
        "protocol_version": 1,
        "event_id": Uuid::new_v4(),
        "kind": "frames_turning_bad",
        "occurred_at": chrono::Utc::now().to_rfc3339(),
        "title": "NGC 7000 – North America: Ha frames are failing",
        "message": "The last 3 Ha frames failed screening.\nMain reason: Clouds.",
        "profile_id": profile,
        "link": "https://guard.example.net/sequence/7",
    })
}

impl Harness {
    async fn send(&self, body: &serde_json::Value) -> (StatusCode, serde_json::Value) {
        self.send_as(body, &self.credential, self.installation)
            .await
    }

    async fn send_as(
        &self,
        body: &serde_json::Value,
        credential: &str,
        installation: Uuid,
    ) -> (StatusCode, serde_json::Value) {
        let response = reqwest::Client::new()
            .post(format!("{}/v1/devices/alerts", self.base))
            .bearer_auth(credential)
            .header("x-installation-id", installation.to_string())
            .json(body)
            .send()
            .await
            .unwrap();
        let code = StatusCode::from_u16(response.status().as_u16()).unwrap();
        (code, response.json().await.unwrap_or(json!(null)))
    }

    fn channels(&self) -> Vec<i64> {
        let mut channels: Vec<i64> = self
            .posts
            .lock()
            .unwrap()
            .by_channel
            .keys()
            .copied()
            .collect();
        channels.sort();
        channels
    }

    fn body(&self, channel: i64) -> String {
        self.posts.lock().unwrap().by_channel[&channel][0].clone()
    }
}

#[tokio::test]
async fn an_alert_from_a_paired_profile_posts_in_that_telescopes_channels() {
    let h = harness().await;
    // Lower case and no braces still match the stored profile.
    let (code, reply) = h.send(&alert(Some(&PROFILE.to_lowercase()))).await;
    assert_eq!(
        (code, reply["status"].as_str()),
        (StatusCode::OK, Some("delivered"))
    );
    // Channel 400 is in a server PSF Guard is not attached to; 100 is only
    // for alerts no telescope matches.
    assert_eq!(h.channels(), vec![300]);
    let body: serde_json::Value = serde_json::from_str(&h.body(300)).unwrap();
    let embed = &body["embeds"][0];
    assert_eq!(embed["footer"]["text"], "PSF Guard · UC131");
    assert_eq!(embed["url"], "https://guard.example.net/sequence/7");
    assert_eq!(body["allowed_mentions"]["parse"], json!([]));
}

#[tokio::test]
async fn an_alert_from_an_unknown_profile_posts_in_psf_guards_own_channels() {
    let h = harness().await;
    let other = Uuid::new_v4().to_string();
    let (_, reply) = h.send(&alert(Some(&other))).await;
    assert_eq!(reply["status"], "delivered");
    assert_eq!(h.channels(), vec![100]);
    assert!(h.body(100).contains("PSF Guard · Guard"));
}

#[tokio::test]
async fn a_revoked_telescope_pairing_no_longer_routes_alerts_to_it() {
    let h = harness().await;
    let telescope = h.state.db.user_telescopes(1).unwrap()[0].id;
    h.state.db.revoke_rig_credentials(telescope).unwrap();
    let (_, reply) = h.send(&alert(Some(PROFILE))).await;
    assert_eq!(reply["status"], "delivered");
    assert_eq!(h.channels(), vec![100]);
}

#[tokio::test]
async fn without_any_channel_nothing_is_recorded_and_a_retry_posts_later() {
    let h = harness().await;
    let route = h.state.db.device_channels(h.device).unwrap()[0].id;
    h.state.db.delete_device_channel(h.device, route).unwrap();
    let body = alert(None);
    let (_, reply) = h.send(&body).await;
    assert_eq!(reply["status"], "no_destinations");
    h.state
        .db
        .add_device_channel(h.device, 10, 101, "alerts")
        .unwrap();
    let (_, reply) = h.send(&body).await;
    assert_eq!(reply["status"], "delivered");
    assert_eq!(h.channels(), vec![101]);
}

#[tokio::test]
async fn a_retry_skips_channels_removed_since_and_posts_in_none_twice() {
    let h = harness().await;
    h.state
        .db
        .add_device_channel(h.device, 10, 101, "alerts-2")
        .unwrap();
    h.posts.lock().unwrap().failing.push(101);
    let body = alert(None);
    assert_eq!(h.send(&body).await.1["status"], "retry");
    assert_eq!(h.channels(), vec![100]);
    // The owner removes the refusing channel: the retry finishes without it
    // and does not post in channel 100 again.
    let route = h.state.db.device_channels(h.device).unwrap()[1].id;
    h.state.db.delete_device_channel(h.device, route).unwrap();
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.posts.lock().unwrap().by_channel[&100].len(), 1);

    // An alert whose only channel is removed before it posts is forgotten,
    // so it posts once a channel is picked.
    h.posts.lock().unwrap().failing.push(100);
    let body = alert(None);
    assert_eq!(h.send(&body).await.1["status"], "retry");
    let route = h.state.db.device_channels(h.device).unwrap()[0].id;
    h.state.db.delete_device_channel(h.device, route).unwrap();
    assert_eq!(h.send(&body).await.1["status"], "no_destinations");
    h.state
        .db
        .add_device_channel(h.device, 10, 102, "alerts-3")
        .unwrap();
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.channels(), vec![100, 102]);
}

#[tokio::test]
async fn a_repeated_alert_posts_once_and_a_changed_one_with_the_same_id_conflicts() {
    let h = harness().await;
    let mut body = alert(Some(PROFILE));
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.posts.lock().unwrap().by_channel[&300].len(), 1);
    body["message"] = json!("Different text");
    assert_eq!(h.send(&body).await.1["status"], "event_conflict");
}

#[tokio::test]
async fn a_test_message_without_channels_of_its_own_reaches_every_telescope_channel() {
    let h = harness().await;
    let route = h.state.db.device_channels(h.device).unwrap()[0].id;
    h.state.db.delete_device_channel(h.device, route).unwrap();
    let mut body = alert(None);
    body["kind"] = json!("test");
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.channels(), vec![300]);
    assert!(h.body(300).contains("test message"));
}

#[tokio::test]
async fn a_thumbnail_is_attached_as_the_embed_image() {
    let h = harness().await;
    let mut body = alert(Some(PROFILE));
    body["jpeg_base64"] = json!(STANDARD.encode([0xff, 0xd8, 1, 2, 0xff, 0xd9]));
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    let posted = h.body(300);
    assert!(posted.contains("attachment://frame.jpg"));
    assert!(posted.contains("filename=\"frame.jpg\""));
    body["event_id"] = json!(Uuid::new_v4());
    body["jpeg_base64"] = json!(STANDARD.encode(b"not a jpeg"));
    assert_eq!(h.send(&body).await.1["status"], "invalid_image");
}

#[tokio::test]
async fn a_stacks_refreshed_summary_posts_like_any_alert() {
    let h = harness().await;
    let mut body = alert(Some(PROFILE));
    body["kind"] = json!("stacks_refreshed");
    body["title"] = json!("M31: stacks refreshed");
    body["message"] = json!("M31 (Autumn) gained 1h 20m and now has 4h 10m: Ha 3h 20m (+1h 20m).");
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.channels(), vec![300]);
    assert!(h.body(300).contains("M31: stacks refreshed"));
}

#[tokio::test]
async fn a_generic_message_posts_like_any_alert_and_an_unknown_kind_is_refused() {
    let h = harness().await;
    let mut body = alert(Some(PROFILE));
    body["kind"] = json!("message");
    body["title"] = json!("Tonight on Ridge 130: M31, NGC 2244");
    body["message"] = json!(
        "Dark from 18:00 to 05:30 PST (11h 30m). Moon 43% lit.\n18:10–22:00 M31: Ha 24 × 300 s"
    );
    assert_eq!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.channels(), vec![300]);
    let posted = h.body(300);
    assert!(posted.contains("Tonight on Ridge 130: M31, NGC 2244"));
    assert!(posted.contains("18:10–22:00 M31"));

    // A kind the Hub does not know is not posted as a message.
    body["event_id"] = json!(Uuid::new_v4());
    body["kind"] = json!("tonights_plan");
    assert_ne!(h.send(&body).await.1["status"], "delivered");
    assert_eq!(h.channels(), vec![300]);
}

#[tokio::test]
async fn malformed_or_stale_alerts_are_refused_without_posting() {
    let h = harness().await;
    let mut stale = alert(Some(PROFILE));
    stale["occurred_at"] = json!((chrono::Utc::now() - chrono::Duration::hours(25)).to_rfc3339());
    let mut link = alert(Some(PROFILE));
    link["link"] = json!("javascript:alert(1)");
    let mut profile = alert(Some("rig one"));
    profile["kind"] = json!("goal_reached");
    let mut extra = alert(Some(PROFILE));
    extra["channel_id"] = json!("300");
    for body in [stale, link, profile, extra] {
        assert_eq!(h.send(&body).await.1["status"], "invalid_event");
    }
    assert!(h.channels().is_empty());
}

#[tokio::test]
async fn only_a_psf_guard_credential_is_accepted() {
    let h = harness().await;
    let (code, _) = h.send_as(&alert(None), &h.credential, Uuid::new_v4()).await;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    let camera = h
        .state
        .db
        .create_device(1, "Pier", DeviceKind::PierCamera)
        .unwrap();
    let installation = Uuid::new_v4();
    let token = h.state.db.issue_device_token(camera.id).unwrap();
    let (_, key) = h
        .state
        .db
        .pair_device(&token, installation, DeviceKind::PierCamera)
        .unwrap()
        .unwrap();
    let (code, _) = h.send_as(&alert(None), &key, installation).await;
    assert_eq!(code, StatusCode::UNAUTHORIZED);
    assert!(h.channels().is_empty());
}

#[tokio::test]
async fn psf_guard_pairs_over_http_with_its_own_kind() {
    let h = harness().await;
    let token = h.state.db.issue_device_token(h.device).unwrap();
    let pair = |kind: &'static str| {
        let (base, token) = (h.base.clone(), token.clone());
        async move {
            reqwest::Client::new()
                .post(format!("{base}/v1/devices/pair"))
                .json(&json!({"protocol_version": 1, "kind": kind,
                    "installation_id": Uuid::new_v4(), "pairing_token": token}))
                .send()
                .await
                .unwrap()
        }
    };
    assert_eq!(pair("pier_camera").await.status().as_u16(), 401);
    let response = pair("psf_guard").await;
    assert_eq!(response.status().as_u16(), 200);
    let reply: serde_json::Value = response.json().await.unwrap();
    assert!(reply["credential"].as_str().unwrap().starts_with("csdc_"));
}
