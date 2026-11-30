use std::time::Duration;

use serde::Deserialize;

use crate::Config;
use crate::client::ErrorBody;
use crate::prices::Economy;

const THROTTLED: Duration = Duration::from_secs(60);
const RUNES_TIMEOUT: Duration = Duration::from_secs(6);
const MOST_RATES: usize = 64;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RuneList {
    #[serde(default)]
    pub as_of: Option<String>,
    #[serde(default)]
    pub basis: Option<String>,
    #[serde(default)]
    pub ber_in_bu: Option<f64>,
    #[serde(default)]
    pub rates: Vec<RuneRate>,
}

impl RuneList {
    pub fn last_season(&self) -> bool {
        self.basis.as_deref() == Some("last season")
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RuneRate {
    pub name: String,
    pub ber: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RunesReply {
    Answer { list: RuneList, etag: Option<String> },
    Unchanged,
    Unauthorized,
    Throttled(Duration),
    Unavailable(String),
    Failed(String),
}

pub(crate) async fn ask(http: &reqwest::Client, config: &Config, economy: &Economy, etag: Option<&str>) -> RunesReply {
    let url = format!(
        "{}/api/v1/runes?mode={}&ladder={}&game={}",
        config.url,
        economy.mode,
        if economy.ladder { 1 } else { 0 },
        economy.game
    );
    let mut request = http
        .get(url)
        .bearer_auth(&config.token)
        .timeout(RUNES_TIMEOUT)
        .header("Accept", "application/json");
    if let Some(etag) = etag {
        request = request.header("If-None-Match", etag);
    }
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => return RunesReply::Unavailable(crate::client::describe(&e)),
    };
    let status = response.status().as_u16();
    let header = |name: &str| {
        (response.headers().get(name))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let (etag, retry_after) = (header("etag"), header("retry-after"));
    match status {
        304 => return RunesReply::Unchanged,
        429 => {
            let wait = retry_after.as_deref().and_then(crate::client::retry_after);
            return RunesReply::Throttled(wait.map_or(THROTTLED, Duration::from_secs));
        }
        _ => {}
    }
    let body = match crate::client::read_body(response).await {
        Ok(body) => body,
        Err(e) => return RunesReply::Unavailable(e.into_message(crate::client::describe)),
    };
    let site_error = serde_json::from_slice::<ErrorBody>(&body).ok().map(|b| b.error);
    match status {
        200 => match parse(&body) {
            Ok(list) => RunesReply::Answer { list, etag },
            Err(why) => RunesReply::Failed(why),
        },
        401 if site_error.is_some() => RunesReply::Unauthorized,
        503 => RunesReply::Unavailable(site_error.map_or("the site answered 503".into(), |e| e.message)),
        _ => RunesReply::Failed(match site_error {
            Some(error) => format!("{} ({})", error.message, error.code),
            None => format!("the site answered {status}"),
        }),
    }
}

fn parse(body: &[u8]) -> Result<RuneList, String> {
    let mut list: RuneList = serde_json::from_slice(body).map_err(|e| format!("runes JSON: {e}"))?;
    let mut seen = std::collections::HashSet::new();
    list.rates.truncate(MOST_RATES);
    list.rates.retain(|rate| {
        rate.ber.is_finite() && rate.ber > 0.0 && !rate.name.trim().is_empty() && seen.insert(rate.name.clone())
    });
    list.ber_in_bu = list.ber_in_bu.filter(|b| b.is_finite() && *b > 0.0);
    Ok(list)
}
