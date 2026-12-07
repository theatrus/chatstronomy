//! Night alerts from a paired PSF Guard server.
//!
//! PSF Guard posts one alert per HTTPS request with its device credential.
//! An alert that carries a N.I.N.A. profile ID posts in the channels of the
//! owner's telescope paired from that profile, in the servers the PSF Guard
//! device is attached to. Without a matching telescope it posts in the
//! device's own channels. The Hub never fetches a URL from the alert, and the
//! client never chooses a channel.

use super::{
    db::{Db, DbError, unix_now},
    devices::{DeviceKind, PROTOCOL_VERSION},
    server::HubState,
};
use axum::{
    Json,
    extract::State,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;
use uuid::Uuid;

const MAX_JPEG: usize = 512 * 1024;
/// A base64 JPEG at its limit plus the text fields.
pub const MAX_BODY: usize = 720 * 1024;
/// The most channels one alert posts in: the same limit as a device's own
/// channels.
const MAX_TARGETS: usize = 8;
/// PSF Guard retries an undelivered alert; an alert older than this is stale.
const MAX_AGE: i64 = 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AlertKind {
    FramesTurningBad,
    GoalReached,
    /// A night's frames were stacked: one target, or a summary of several.
    StacksRefreshed,
    /// Any other message PSF Guard sends, such as a rig's plan for tonight.
    /// It posts like any alert, so PSF Guard can add alerts without a Hub
    /// release.
    Message,
    /// Sent from PSF Guard's Send test button.
    Test,
}

// Never derive Debug on a type that may hold an image or a secret.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alert {
    pub protocol_version: u32,
    pub event_id: Uuid,
    pub kind: AlertKind,
    pub occurred_at: chrono::DateTime<chrono::Utc>,
    pub title: String,
    pub message: String,
    /// The N.I.N.A. profile whose frames raised the alert.
    #[serde(default)]
    pub profile_id: Option<String>,
    /// A link to the alert in the owner's PSF Guard. Shown, never fetched.
    #[serde(default)]
    pub link: Option<String>,
    #[serde(default)]
    pub jpeg_base64: Option<String>,
}

fn printable(value: &str, limit: usize, newlines: bool) -> bool {
    value.chars().count() <= limit
        && !value.chars().any(|ch| {
            (ch.is_control() && !(newlines && ch == '\n'))
                || matches!(ch, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// N.I.N.A. writes profile GUIDs with or without braces and in either case.
fn normalize_profile(value: &str) -> Option<String> {
    let value = value.trim().trim_start_matches('{').trim_end_matches('}');
    let parsed = Uuid::parse_str(value).ok()?;
    (!parsed.is_nil()).then(|| parsed.hyphenated().to_string())
}

impl Alert {
    fn check(&self) -> Result<Option<Vec<u8>>, &'static str> {
        let age = unix_now() - self.occurred_at.timestamp();
        let link_ok = self.link.as_deref().is_none_or(|link| {
            link.len() <= 500
                && (link.starts_with("https://") || link.starts_with("http://"))
                && !link.chars().any(|ch| ch.is_whitespace() || ch.is_control())
        });
        if self.protocol_version != PROTOCOL_VERSION
            || self.event_id.is_nil()
            || self.title.trim().is_empty()
            || !printable(&self.title, 200, false)
            || !printable(&self.message, 2000, true)
            || !(-60..=MAX_AGE).contains(&age)
            || !link_ok
            || self
                .profile_id
                .as_deref()
                .is_some_and(|p| p.len() > 64 || normalize_profile(p).is_none())
        {
            return Err("invalid_event");
        }
        let Some(encoded) = &self.jpeg_base64 else {
            return Ok(None);
        };
        if encoded.len() > MAX_JPEG.div_ceil(3) * 4 {
            return Err("invalid_image");
        }
        let bytes = STANDARD.decode(encoded).map_err(|_| "invalid_image")?;
        // The envelope only: Discord validates the picture itself.
        if bytes.len() > MAX_JPEG
            || bytes.len() < 4
            || !bytes.starts_with(&[0xff, 0xd8])
            || !bytes.ends_with(&[0xff, 0xd9])
        {
            return Err("invalid_image");
        }
        Ok(Some(bytes))
    }
}

/// One channel an alert posts in, and the telescope it belongs to, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Target {
    guild: i64,
    channel: i64,
    telescope: Option<String>,
}

enum Reservation {
    Ready,
    Conflict,
    NoDestinations,
}

impl Db {
    /// Where an alert from this PSF Guard device posts right now.
    pub(crate) fn alert_targets(
        &self,
        device: i64,
        kind: AlertKind,
        profile: Option<&str>,
    ) -> Result<Vec<Target>, DbError> {
        let telescope_channels = |profile: Option<&str>| {
            // Same owner, an unrevoked pairing from that profile, and only in
            // servers where the owner or a manager attached PSF Guard.
            self.with_conn(|c| {
                c.prepare(
                    "SELECT DISTINCT tc.guild_id, tc.channel_id, t.name, tc.id
                     FROM devices d
                     JOIN telescopes t ON t.owner_id = d.owner_id
                     JOIN telescope_channels tc ON tc.telescope_id = t.id
                     JOIN device_attachments a ON a.device_id = d.id AND a.guild_id = tc.guild_id
                     WHERE d.id = ?1 AND d.kind = 'psf_guard'
                       AND (?2 IS NULL OR EXISTS (
                           SELECT 1 FROM rig_credentials rc
                           WHERE rc.telescope_id = t.id AND rc.revoked_at IS NULL
                             AND lower(trim(rc.profile_id, '{}')) = ?2))
                     ORDER BY tc.id LIMIT ?3",
                )?
                .query_map(params![device, profile, MAX_TARGETS as i64], |r| {
                    Ok(Target {
                        guild: r.get(0)?,
                        channel: r.get(1)?,
                        telescope: Some(r.get(2)?),
                    })
                })?
                .collect::<rusqlite::Result<Vec<_>>>()
            })
        };
        if let Some(profile) = profile {
            let matched = telescope_channels(Some(profile))?;
            if !matched.is_empty() {
                return Ok(matched);
            }
        }
        let own: Vec<Target> = self.with_conn(|c| {
            c.prepare(
                "SELECT dc.guild_id, dc.channel_id FROM device_channels dc
                 JOIN devices d ON d.id = dc.device_id
                 WHERE dc.device_id = ?1 AND d.kind = 'psf_guard' ORDER BY dc.id",
            )?
            .query_map([device], |r| {
                Ok(Target {
                    guild: r.get(0)?,
                    channel: r.get(1)?,
                    telescope: None,
                })
            })?
            .collect()
        })?;
        if own.is_empty() && kind == AlertKind::Test && profile.is_none() {
            // A test from PSF Guard names no rig: show every telescope channel
            // an alert could reach.
            return telescope_channels(None);
        }
        Ok(own)
    }

    fn reserve_alert(
        &self,
        device: i64,
        alert: &Alert,
        hash: &str,
        targets: &[Target],
    ) -> Result<Reservation, DbError> {
        self.with_conn(|c| {
            let tx = c.unchecked_transaction()?;
            tx.execute(
                "DELETE FROM device_events WHERE received_at < ?1",
                [unix_now() - 7 * 86400],
            )?;
            let old: Option<String> = tx
                .query_row(
                    "SELECT payload_hash FROM device_events WHERE device_id=?1 AND event_id=?2",
                    params![device, alert.event_id.to_string()],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(old) = old {
                return Ok(if old == hash {
                    Reservation::Ready
                } else {
                    Reservation::Conflict
                });
            }
            // Nothing is recorded without a destination, so a retry after the
            // owner picks a channel still posts.
            if targets.is_empty() {
                return Ok(Reservation::NoDestinations);
            }
            tx.execute(
                "INSERT INTO device_events(device_id,event_id,payload_hash,received_at) VALUES(?1,?2,?3,?4)",
                params![device, alert.event_id.to_string(), hash, unix_now()],
            )?;
            for target in targets {
                tx.execute(
                    "INSERT INTO device_alert_targets(device_id,event_id,guild_id,channel_id) VALUES(?1,?2,?3,?4)",
                    params![device, alert.event_id.to_string(), target.guild, target.channel],
                )?;
            }
            tx.commit()?;
            Ok(Reservation::Ready)
        })
    }

    fn pending_alert_channels(&self, device: i64, event: Uuid) -> Result<Vec<i64>, DbError> {
        self.with_conn(|c| {
            c.prepare(
                "SELECT channel_id FROM device_alert_targets
                 WHERE device_id=?1 AND event_id=?2 AND delivered_at IS NULL",
            )?
            .query_map(params![device, event.to_string()], |r| r.get(0))?
            .collect()
        })
    }

    /// Forget a channel the alert no longer posts in, so a retry does not
    /// wait for it.
    fn drop_alert_channel(&self, device: i64, event: Uuid, channel: i64) -> Result<(), DbError> {
        self.with_conn(|c| {
            c.execute(
                "DELETE FROM device_alert_targets
                 WHERE device_id=?1 AND event_id=?2 AND channel_id=?3 AND delivered_at IS NULL",
                params![device, event.to_string(), channel],
            )
            .map(|_| ())
        })
    }

    /// Whether the alert posted in any channel. When it posted nowhere and
    /// waits for no channel, its record is removed, so a retry after the
    /// owner picks a channel posts it.
    fn alert_posted_anywhere(&self, device: i64, event: Uuid) -> Result<bool, DbError> {
        self.with_conn(|c| {
            let tx = c.unchecked_transaction()?;
            let targets: i64 = tx.query_row(
                "SELECT COUNT(*) FROM device_alert_targets WHERE device_id=?1 AND event_id=?2",
                params![device, event.to_string()],
                |r| r.get(0),
            )?;
            if targets == 0 {
                tx.execute(
                    "DELETE FROM device_events WHERE device_id=?1 AND event_id=?2",
                    params![device, event.to_string()],
                )?;
            }
            tx.commit()?;
            Ok(targets > 0)
        })
    }

    fn alert_delivered(&self, device: i64, event: Uuid, channel: i64) -> Result<(), DbError> {
        self.with_conn(|c| {
            c.execute(
                "UPDATE device_alert_targets SET delivered_at=?4
                 WHERE device_id=?1 AND event_id=?2 AND channel_id=?3",
                params![device, event.to_string(), channel, unix_now()],
            )
            .map(|_| ())
        })
    }
}

fn status(status: &'static str) -> Response {
    let retry = matches!(status, "retry" | "rate_limited");
    Json(json!({"status": status, "retry_after_seconds": if retry { 60 } else { 0 }}))
        .into_response()
}

/// `POST /v1/devices/alerts`: authenticated by the device credential and its
/// installation ID, like timelapse uploads.
pub async fn receive(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    let value = |key: &str| headers.get(key).and_then(|v| v.to_str().ok());
    let Some(credential) = value("authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| v.len() <= 256)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Some(installation) = value("x-installation-id")
        .and_then(|v| Uuid::parse_str(v).ok())
        .filter(|id| !id.is_nil())
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(Some(device)) =
        state
            .db
            .authenticate_device(credential, installation, DeviceKind::PsfGuard)
    else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let Ok(alert) = serde_json::from_slice::<Alert>(&body) else {
        return status("invalid_event");
    };
    if !state.limits.device_events.check(&device.to_string()) {
        return status("rate_limited");
    }
    let http = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .build()
    {
        Ok(http) => http,
        Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
    };
    status(deliver(&state, &http, device, &alert).await)
}

pub(crate) async fn deliver(
    state: &HubState,
    http: &reqwest::Client,
    device: i64,
    alert: &Alert,
) -> &'static str {
    let image = match alert.check() {
        Ok(image) => image,
        Err(e) => return e,
    };
    let Some(checker) = &state.guild_checker else {
        return "retry";
    };
    if state.config.discord.bot_token.is_empty() {
        return "retry";
    }
    let Ok(Some(record)) = state.db.get_device(device) else {
        return "retry";
    };
    let profile = alert.profile_id.as_deref().and_then(normalize_profile);
    let current = |state: &HubState| {
        state
            .db
            .alert_targets(device, alert.kind, profile.as_deref())
    };
    let Ok(targets) = current(state) else {
        return "retry";
    };
    let hash =
        super::auth::sha256_b64url(&serde_json::to_string(alert).expect("serializable alert"));
    match state.db.reserve_alert(device, alert, &hash, &targets) {
        Ok(Reservation::Ready) => {}
        Ok(Reservation::Conflict) => return "event_conflict",
        Ok(Reservation::NoDestinations) => return "no_destinations",
        Err(_) => return "retry",
    }
    let Ok(pending) = state.db.pending_alert_channels(device, alert.event_id) else {
        return "retry";
    };
    let footer = |telescope: Option<&str>| match (alert.kind, telescope) {
        (AlertKind::Test, _) => format!("PSF Guard · {} · test message", record.name),
        (_, Some(telescope)) => format!("PSF Guard · {telescope}"),
        (_, None) => format!("PSF Guard · {}", record.name),
    };
    let mut delivered = true;
    for channel in pending {
        // Recheck the route right before posting: the owner may have removed
        // the channel, revoked the telescope or detached PSF Guard meanwhile.
        let Ok(now) = current(state) else {
            delivered = false;
            continue;
        };
        let Some(target) = now.into_iter().find(|t| t.channel == channel) else {
            // The channel no longer takes this alert: stop waiting for it.
            if state
                .db
                .drop_alert_channel(device, alert.event_id, channel)
                .is_err()
            {
                delivered = false;
            }
            continue;
        };
        if !state.device_connections.discord_allows(channel)
            || !checker.bot_in_guild(target.guild as u64).await
            || !checker
                .channel_in_guild(channel as u64, target.guild as u64)
                .await
        {
            delivered = false;
            continue;
        }
        let mut embed = json!({
            "title": alert.title,
            "description": alert.message,
            "timestamp": alert.occurred_at.to_rfc3339(),
            "footer": {"text": footer(target.telescope.as_deref())},
        });
        if let Some(link) = &alert.link {
            embed["url"] = json!(link);
        }
        let url = format!(
            "{}/api/v10/channels/{}/messages",
            state.config.discord.base_url.trim_end_matches('/'),
            channel as u64
        );
        let request = http.post(url).header(
            "authorization",
            format!("Bot {}", state.config.discord.bot_token),
        );
        let request = match &image {
            Some(bytes) => {
                embed["image"] = json!({"url": "attachment://frame.jpg"});
                let payload = json!({"allowed_mentions": {"parse": []}, "embeds": [embed],
                    "attachments": [{"id": 0, "filename": "frame.jpg"}]});
                let part = reqwest::multipart::Part::bytes(bytes.clone())
                    .file_name("frame.jpg")
                    .mime_str("image/jpeg")
                    .expect("constant MIME");
                request.multipart(
                    reqwest::multipart::Form::new()
                        .text("payload_json", payload.to_string())
                        .part("files[0]", part),
                )
            }
            None => request.json(&json!({"allowed_mentions": {"parse": []}, "embeds": [embed]})),
        };
        let Ok(response) = request.send().await else {
            delivered = false;
            continue;
        };
        state
            .device_connections
            .discord_observe(channel, response.status(), response.headers());
        if !response.status().is_success()
            || state
                .db
                .alert_delivered(device, alert.event_id, channel)
                .is_err()
        {
            delivered = false;
        }
    }
    if !delivered {
        return "retry";
    }
    // Every channel the alert was meant for may have been removed before
    // it posted anywhere.
    match state.db.alert_posted_anywhere(device, alert.event_id) {
        Ok(true) => "delivered",
        Ok(false) => "no_destinations",
        Err(_) => "retry",
    }
}

#[cfg(test)]
mod tests;
