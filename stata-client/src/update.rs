use std::cmp::Ordering;
use std::fmt;
use std::time::Duration;

use serde::Deserialize;

use crate::client::{describe, read_body};

const LATEST_API: &str = "https://api.github.com/repos/statagg/overlay/releases/latest";
const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: usize = 3;
const MAX_TAG: usize = 32;

#[derive(Deserialize)]
struct Release {
    tag_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Option<String>,
}

impl Version {
    pub fn parse(text: &str) -> Option<Version> {
        if text.len() > MAX_TAG {
            return None;
        }
        let text = text.strip_prefix(['v', 'V']).unwrap_or(text);
        let allowed = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-');
        if !text.bytes().all(allowed) {
            return None;
        }
        let text = text.split('+').next().unwrap_or(text);
        let (core, pre) = match text.split_once('-') {
            Some((core, pre)) if !pre.is_empty() => (core, Some(pre.to_string())),
            Some(_) => return None,
            None => (text, None),
        };
        let number = |part: &str| {
            if part.bytes().all(|b| b.is_ascii_digit()) {
                part.parse::<u64>().ok()
            } else {
                None
            }
        };
        let mut parts = core.split('.').map(number);
        let major = parts.next()??;
        let minor = parts.next()??;
        let patch = parts.next().unwrap_or(Some(0))?;
        if parts.next().is_some() {
            return None;
        }
        Some(Version { major, minor, patch, pre })
    }

    pub fn newer_than(&self, running: &str) -> bool {
        Version::parse(running).is_some_and(|running| *self > running)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Version) -> Ordering {
        let core = |v: &Version| (v.major, v.minor, v.patch);
        core(self).cmp(&core(other)).then_with(|| match (&self.pre, &other.pre) {
            (None, None) => Ordering::Equal,
            (None, Some(_)) => Ordering::Greater,
            (Some(_), None) => Ordering::Less,
            (Some(a), Some(b)) => a.cmp(b),
        })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Version) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        match &self.pre {
            Some(pre) => write!(f, "-{pre}"),
            None => Ok(()),
        }
    }
}

pub async fn latest_release() -> Result<Version, String> {
    latest_at(LATEST_API).await
}

async fn latest_at(url: &str) -> Result<Version, String> {
    let origin = reqwest::Url::parse(url).map_err(|e| format!("the address: {e}"))?;
    let redirects = reqwest::redirect::Policy::custom(move |attempt| {
        if attempt.previous().len() <= MAX_REDIRECTS && same_origin(attempt.url(), &origin) {
            attempt.follow()
        } else {
            attempt.stop()
        }
    });
    let builder = crate::http_client(url).redirect(redirects).timeout(TIMEOUT);
    let http = builder.build().map_err(|e| format!("HTTP client: {e}"))?;
    let request = http.get(url).header("Accept", "application/vnd.github+json");
    let response = request.send().await.map_err(|e| describe(&e))?;
    let status = response.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let body = read_body(response).await.map_err(|e| e.into_message(describe))?;
    parse(&body)
}

fn same_origin(to: &reqwest::Url, origin: &reqwest::Url) -> bool {
    to.scheme() == origin.scheme()
        && to.host_str() == origin.host_str()
        && to.port_or_known_default() == origin.port_or_known_default()
}

fn parse(body: &[u8]) -> Result<Version, String> {
    let release: Release = serde_json::from_slice(body).map_err(|e| format!("release JSON: {e}"))?;
    Version::parse(&release.tag_name)
        .ok_or_else(|| format!("the tag is not a version ({} bytes)", release.tag_name.len()))
}
