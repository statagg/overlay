use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::Config;
use crate::client::ErrorBody;

pub(crate) const POLL: Duration = Duration::from_secs(45);
const THROTTLED: Duration = Duration::from_secs(60);
const MIN_THROTTLED: Duration = Duration::from_secs(5);
const MAX_ALERTS: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub struct TzAlert {
    pub id: String,
    pub zones: Vec<TzZone>,
    pub starts_at: DateTime<Utc>,
    pub ends_at: DateTime<Utc>,
    pub starred: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TzZone {
    pub name: String,
    pub act: Option<u8>,
}

impl TzAlert {
    pub fn names(&self) -> String {
        (self.zones.iter())
            .map(|zone| zone.name.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Deserialize)]
struct AlertJson {
    id: String,
    zones: Vec<ZoneJson>,
    starts_at: String,
    ends_at: String,
    #[serde(rename = "url")]
    _url: String,
    starred: Option<bool>,
}

#[derive(Deserialize)]
struct ZoneJson {
    #[serde(rename = "key")]
    _key: String,
    name: String,
    act: Option<u8>,
}

#[derive(Debug, PartialEq)]
pub(crate) enum Polled {
    Changed(Vec<TzAlert>),
    Unchanged,
    Throttled(Duration),
    Unauthorized,
    Failed { kind: String, why: String },
}

pub(crate) async fn poll(
    http: &reqwest::Client,
    config: &Config,
    etag: &mut Option<String>,
) -> Polled {
    let url = format!("{}/api/v1/tz/alerts?all=1", config.url);
    let mut request = http
        .get(url)
        .bearer_auth(&config.token)
        .header("Accept", "application/json");
    if let Some(etag) = etag.as_deref() {
        request = request.header("If-None-Match", etag);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => {
            return Polled::Failed {
                kind: "unreachable".into(),
                why: crate::client::describe(&e),
            };
        }
    };
    let status = response.status().as_u16();
    let header = |name: &str| {
        (response.headers().get(name))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let (new_etag, retry_after) = (header("etag"), header("retry-after"));
    match status {
        304 => return Polled::Unchanged,
        429 => {
            let wait = retry_after.as_deref().and_then(crate::client::retry_after);
            return Polled::Throttled(wait.map_or(THROTTLED, Duration::from_secs).max(MIN_THROTTLED));
        }
        _ => {}
    }
    let body = match crate::client::read_body(response).await {
        Ok(body) => body,
        Err(error) => {
            let kind = match &error {
                crate::client::BodyError::TooLarge => "too_large",
                crate::client::BodyError::Broken(_) => "unreachable",
            };
            return Polled::Failed {
                kind: kind.into(),
                why: error.into_message(crate::client::describe),
            };
        }
    };
    match status {
        200 => match parse(&body) {
            Ok(alerts) => {
                *etag = new_etag;
                Polled::Changed(alerts)
            }
            Err(why) => Polled::Failed {
                kind: "malformed".into(),
                why,
            },
        },
        401 if serde_json::from_slice::<ErrorBody>(&body).is_ok() => Polled::Unauthorized,
        _ => Polled::Failed {
            kind: format!("HTTP {status}"),
            why: format!("the site answered {status}"),
        },
    }
}

fn parse(body: &[u8]) -> Result<Vec<TzAlert>, String> {
    let alerts: Vec<AlertJson> =
        serde_json::from_slice(body).map_err(|e| format!("alerts JSON: {e}"))?;
    let time = |field: &str, at: &str| {
        DateTime::parse_from_rfc3339(at)
            .map(|at| at.with_timezone(&Utc))
            .map_err(|e| format!("alerts JSON: {field} is not a time ({e}): {}", crate::printable(at)))
    };
    (alerts.into_iter().take(MAX_ALERTS))
        .map(|alert| {
            Ok(TzAlert {
                starts_at: time("starts_at", &alert.starts_at)?,
                ends_at: time("ends_at", &alert.ends_at)?,
                id: alert.id,
                zones: (alert.zones.into_iter())
                    .map(|zone| TzZone {
                        name: zone.name,
                        act: zone.act,
                    })
                    .collect(),
                starred: alert.starred.unwrap_or(false),
            })
        })
        .collect()
}
