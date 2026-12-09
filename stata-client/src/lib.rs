mod client;
mod crop;
mod currencies;
mod looks;
mod market;
pub mod pairing;
mod prices;
mod queue;
mod reports;
mod runes;
pub mod store;
mod tz;
mod update;

pub use client::{Outcome, Revoked, StataClient, StataHandle, WebLogin, revoke};
pub use crop::{MAX_CROP_BYTES, encode_crop};
pub use currencies::{CurrenciesReply, CurrencyList};
pub use looks::{Art, BaseLooks, Looks};
pub use market::{CurrencyPart, Market, MarketItem, MarketReply, MarketRequest};
pub use prices::{
    Economy, FilledPrice, ModelAnswer, PriceItem, PriceReply, PriceRequest, PriceScale, Prices, RunePrice, ScaleAnchor,
    SocketedRolls,
};
pub use queue::clear_queue;
pub use reports::{MAX_NOTE_CHARS, ReadReport, Refusal, Report, ReportKind, Reported, Trigger};
pub use runes::{RuneList, RunesReply};
pub use tz::{TzAlert, TzZone};
pub use update::{Version, latest_release};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub overlay_version: String,
    pub parse: serde_json::Value,
    pub lines: Vec<Line>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_score: Option<f32>,
    pub economy: Economy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture: Option<serde_json::Value>,
}

impl Item {
    fn sendable(&self) -> Item {
        Item {
            lines: self
                .lines
                .iter()
                .filter(|line| !line.raw.trim().is_empty())
                .cloned()
                .collect(),
            ..self.clone()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub raw: String,
    pub color: String,
    #[serde(rename = "box")]
    pub bounds: LineBox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineBox {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub key: String,
    pub item: Item,
    pub crop: Vec<u8>,
}

impl Listing {
    pub fn new(item: Item, crop_webp: Vec<u8>) -> Self {
        Listing {
            key: uuid::Uuid::new_v4().to_string(),
            item,
            crop: crop_webp,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Config {
    pub url: String,
    pub token: String,
}

impl std::fmt::Debug for Config {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Config")
            .field("url", &self.url)
            .field("token", &"<set>")
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    pub url: String,
}

impl Site {
    pub fn with_token(&self, token: String) -> Config {
        Config {
            url: self.url.clone(),
            token,
        }
    }

    pub fn pair_url(&self) -> String {
        format!("{}/pair", self.url)
    }
}

impl Config {
    pub fn site(&self) -> Site {
        Site {
            url: self.url.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenSource {
    Env,
    Paired,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Setup {
    Ready(Config, TokenSource),
    Pair(Site),
}

pub const PRINTED_CHARS: usize = 200;

pub fn printable(text: &str) -> String {
    let mut chars = text.chars();
    let mut kept: String = (chars.by_ref().take(PRINTED_CHARS))
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let left = chars.count();
    if left > 0 {
        kept.push_str(&format!("… ({left} more characters)"));
    }
    kept
}

pub const PUBLIC_SITE: &str = "https://stata.gg";

pub(crate) const USER_AGENT: &str = concat!("stata-overlay/", env!("CARGO_PKG_VERSION"), " (windows)");

pub(crate) fn http_client(site: &str) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT);
    if is_plain_http(site) {
        builder.no_proxy()
    } else {
        builder
    }
}

fn is_plain_http(site: &str) -> bool {
    reqwest::Url::parse(site).is_ok_and(|url| url.scheme() == "http")
}

impl Setup {
    pub fn from_values(var: impl Fn(&str) -> Option<String>) -> Result<Setup, String> {
        setup(var, store::load_stored, store::save)
    }
}

fn paired_token(
    using: &str,
    defaulted: bool,
    stored: Option<store::Stored>,
) -> (Option<(String, TokenSource)>, bool) {
    match stored {
        Some(store::Stored::Bound { site, token }) if store::normalize_site(&site) == using => {
            (Some((token, TokenSource::Paired)), false)
        }
        Some(store::Stored::Legacy(token)) if defaulted => (Some((token, TokenSource::Paired)), true),
        Some(store::Stored::Legacy(_)) => {
            println!("[Stata] saved sign-in has no site, pairing again");
            (None, false)
        }
        Some(store::Stored::Bound { .. }) => {
            println!("[Stata] saved sign-in is for another site, pairing again");
            (None, false)
        }
        None => (None, false),
    }
}

pub(crate) fn setup(
    var: impl Fn(&str) -> Option<String>,
    stored: impl FnOnce() -> Option<store::Stored>,
    rewrite_legacy: impl FnOnce(&str, &str) -> Result<(), String>,
) -> Result<Setup, String> {
    let set = |name: &str| {
        var(name)
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
    };
    let own_url = set("STATA_URL");
    let defaulted = own_url.is_none();
    let own = |name: &str| if defaulted { None } else { set(name) };
    let url = store::normalize_site(own_url.as_deref().unwrap_or(PUBLIC_SITE));
    let (token, legacy) = match own("STATA_TOKEN") {
        Some(token) => (Some((token, TokenSource::Env)), false),
        None => paired_token(&url, defaulted, stored()),
    };
    let secure = url.starts_with("https://")
        || url.strip_prefix("http://").is_some_and(is_this_machine);
    if !secure {
        return Err(format!(
            "STATA_URL must start with https://, http:// only for localhost (it is {url:?})"
        ));
    }
    if legacy
        && let Some((token, _)) = &token
        && let Err(e) = rewrite_legacy(&url, token)
    {
        println!("[Stata] saved sign-in not rewritten for its site ({e})");
    }
    let site = Site { url };
    Ok(match token {
        Some((token, source)) => Setup::Ready(site.with_token(token), source),
        None => Setup::Pair(site),
    })
}

fn is_this_machine(rest: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.split(':').next().unwrap_or(""),
    };
    ["localhost", "127.0.0.1", "::1"].contains(&host.to_ascii_lowercase().as_str())
}
