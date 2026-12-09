use std::fs;
use std::io;
use std::path::PathBuf;

use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};

use crate::client::{BodyError, ErrorBody, describe, not_the_site, read_body, retry_after};
use crate::queue::{is_file_name, next_attempt};
use crate::{Config, Item, Line, Outcome};

pub const MAX_REPORT_BYTES: usize = 64 * 1024;
pub const MAX_OCR_INPUT_BYTES: usize = 300 * 1024;
pub const MAX_SCREEN_CROP_BYTES: usize = 1024 * 1024;
pub const MAX_NOTE_CHARS: usize = 500;

const WAITING_KEEP: usize = 50;

const DAILY_LIMIT: &str = "daily_limit";
const REPORTS_FULL: &str = "reports_full";
const DEFAULT_WAIT: u64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ReportKind {
    Reported,
    Refused,
    Flagged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trigger {
    User,
    Auto,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refusal {
    pub status: u16,
    pub code: String,
    pub body: serde_json::Value,
}

impl Refusal {
    pub fn of(outcome: &Outcome) -> Option<Refusal> {
        match outcome {
            Outcome::Refused { status, code, message } => Some(Refusal {
                status: *status,
                code: code.clone(),
                body: serde_json::json!({ "error": { "code": code, "message": message } }),
            }),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub kind: ReportKind,
    pub trigger: Trigger,
    pub overlay_version: String,
    pub capture: Option<serde_json::Value>,
    pub lines: Vec<Line>,
    pub parse: Option<serde_json::Value>,
    pub refusal: Option<Refusal>,
    pub listing_id: Option<String>,
    pub note: Option<String>,
}

impl Report {
    pub fn new(kind: ReportKind, trigger: Trigger, item: &Item) -> Report {
        let item = item.sendable();
        Report {
            kind,
            trigger,
            overlay_version: item.overlay_version,
            capture: item.capture,
            lines: item.lines,
            parse: item.parse.is_object().then_some(item.parse),
            refusal: None,
            listing_id: None,
            note: None,
        }
    }

    pub fn with_note(self, note: &str) -> Report {
        let note = note.trim();
        Report {
            note: (!note.is_empty()).then(|| note.chars().take(MAX_NOTE_CHARS).collect()),
            ..self
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ReadReport {
    pub key: String,
    pub report: Report,
    pub ocr_input: Vec<u8>,
    pub screen_crop: Option<Vec<u8>>,
}

impl ReadReport {
    pub fn new(report: Report, ocr_input: Vec<u8>, screen_crop: Option<Vec<u8>>) -> ReadReport {
        let screen_crop = screen_crop.filter(|png| {
            let fits = png.len() <= MAX_SCREEN_CROP_BYTES;
            if !fits {
                println!("[Stata] Report: the screen's crop is {} KB, over 1 MB: sent without it", png.len() / 1024);
            }
            fits
        });
        ReadReport {
            key: uuid::Uuid::new_v4().to_string(),
            report,
            ocr_input,
            screen_crop,
        }
    }

    fn json(&self) -> Result<String, String> {
        let json = serde_json::to_string(&self.report).map_err(|e| format!("report JSON: {e}"))?;
        if json.len() > MAX_REPORT_BYTES {
            return Err(format!("the report is {} KB, over 64 KB", json.len() / 1024));
        }
        if self.ocr_input.is_empty() {
            return Err("no picture of the read".to_string());
        }
        if self.ocr_input.len() > MAX_OCR_INPUT_BYTES {
            return Err(format!("the picture is {} KB, over 300 KB", self.ocr_input.len() / 1024));
        }
        Ok(json)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Reported {
    Sent { id: String },
    Kept { reason: String },
    DailyLimit,
    Refused {
        status: u16,
        code: String,
        message: String,
    },
    Failed(String),
    AfterPairing,
}

impl Reported {
    pub fn unauthorized(&self) -> bool {
        match self {
            Reported::Refused { status: 401, code, .. } => code != "unexpected_answer",
            Reported::AfterPairing => true,
            _ => false,
        }
    }

    pub fn panel_text(&self) -> String {
        match self {
            Reported::Sent { .. } => "Report sent".to_string(),
            Reported::Kept { .. } => "Report saved, will send later".to_string(),
            Reported::DailyLimit => "Daily report limit reached, try tomorrow".to_string(),
            Reported::Refused { message, .. } => format!("Report not sent: {message}"),
            Reported::Failed(why) => format!("Report not sent: {why}"),
            Reported::AfterPairing => {
                "Report kept: stata.gg dropped the pairing. Sends once paired again".to_string()
            }
        }
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    Done(Reported),
    Later { reason: String, wait: u64, full: bool },
    DailyLimit { wait: u64 },
}

pub(crate) async fn post(http: &reqwest::Client, config: &Config, report: &ReadReport) -> Answer {
    let json = match report.json() {
        Ok(json) => json,
        Err(why) => return Answer::Done(Reported::Failed(why)),
    };
    let jpeg = Part::bytes(report.ocr_input.clone())
        .file_name("ocr_input.jpg")
        .mime_str("image/jpeg")
        .expect("a valid mime type");
    let mut form = Form::new().text("report", json).part("ocr_input", jpeg);
    if let Some(png) = &report.screen_crop {
        let png = Part::bytes(png.clone())
            .file_name("screen_crop.png")
            .mime_str("image/png")
            .expect("a valid mime type");
        form = form.part("screen_crop", png);
    }
    let request = http
        .post(format!("{}/api/v1/read-reports", config.url))
        .bearer_auth(&config.token)
        .header("Accept", "application/json")
        .header("Idempotency-Key", &report.key)
        .multipart(form);
    let response = match request.send().await {
        Ok(response) => response,
        Err(e) => return later(describe(&e), 0),
    };
    let status = response.status().as_u16();
    let header = |name: &str| {
        (response.headers().get(name))
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let location = header("location");
    let wait = header("retry-after").as_deref().and_then(retry_after);
    match read_body(response).await {
        Ok(body) => judge(status, location.as_deref(), wait, &body),
        Err(BodyError::TooLarge) => Answer::Done(Reported::Failed(BodyError::TooLarge.into_message(describe))),
        Err(BodyError::Broken(error)) => later(describe(&error), 0),
    }
}

fn later(reason: String, wait: u64) -> Answer {
    Answer::Later { reason, wait, full: false }
}

fn judge(status: u16, location: Option<&str>, wait: Option<u64>, body: &[u8]) -> Answer {
    #[derive(Deserialize)]
    struct Created {
        id: String,
    }
    let site_error = serde_json::from_slice::<ErrorBody>(body).ok().map(|b| b.error);
    let refused = |code: &str, message: String| {
        Answer::Done(Reported::Refused {
            status,
            code: code.to_string(),
            message,
        })
    };
    match status {
        200..=299 => match serde_json::from_slice::<Created>(body) {
            Ok(created) => Answer::Done(Reported::Sent { id: created.id }),
            Err(_) => refused(
                "unexpected_answer",
                not_the_site(format!("HTTP {status} without the report's id, not the site's answer")),
            ),
        },
        300..=399 => refused(
            "redirected",
            not_the_site(format!("redirected to {}, away from the site", location.unwrap_or("nowhere"))),
        ),
        429 => match site_error {
            Some(error) if error.code == DAILY_LIMIT => Answer::DailyLimit {
                wait: wait.unwrap_or(DEFAULT_WAIT),
            },
            Some(error) if error.code == REPORTS_FULL => Answer::Later {
                reason: error.message,
                wait: wait.unwrap_or(DEFAULT_WAIT),
                full: true,
            },
            Some(error) => later(format!("HTTP 429: {}", error.message), wait.unwrap_or(0)),
            None => later("HTTP 429".to_string(), wait.unwrap_or(0)),
        },
        408 | 500..=599 => later(
            match site_error {
                Some(error) => format!("HTTP {status}: {}", error.message),
                None => format!("HTTP {status}"),
            },
            wait.unwrap_or(0),
        ),
        _ => match site_error {
            Some(error) if status == 401 => {
                eprintln!("[Stata] {} (check STATA_TOKEN)", crate::printable(&error.message));
                refused(&error.code, error.message)
            }
            Some(error) => refused(&error.code, error.message),
            None => refused("unexpected_answer", format!("HTTP {status}")),
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Waiting {
    pub key: String,
    pub report: Report,
    pub screen_crop: bool,
    pub attempts: u32,
    pub next_attempt: u64,
    pub last_error: String,
}

#[derive(Clone)]
pub(crate) struct ReportQueue {
    dir: PathBuf,
}

impl ReportQueue {
    pub fn new(dir: impl Into<PathBuf>) -> ReportQueue {
        ReportQueue { dir: dir.into() }
    }

    fn path(&self, key: &str, extension: &str) -> io::Result<PathBuf> {
        if !is_file_name(key) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "a report key may only name its own file"));
        }
        Ok(self.dir.join(format!("{key}.{extension}")))
    }

    pub fn push(&self, report: &ReadReport, error: &str, now: u64, wait: u64) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.path(&report.key, "jpg")?, &report.ocr_input)?;
        if let Some(png) = &report.screen_crop {
            fs::write(self.path(&report.key, "png")?, png)?;
        }
        self.save(&Waiting {
            key: report.key.clone(),
            report: report.report.clone(),
            screen_crop: report.screen_crop.is_some(),
            attempts: 1,
            next_attempt: next_attempt(now, 1, wait),
            last_error: error.to_string(),
        })?;
        self.trim();
        Ok(())
    }

    fn save(&self, waiting: &Waiting) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(waiting).map_err(io::Error::other)?;
        let temporary = self.path(&waiting.key, "json.tmp")?;
        fs::write(&temporary, json)?;
        fs::rename(&temporary, self.path(&waiting.key, "json")?)
    }

    fn entries(&self) -> io::Result<Vec<(String, PathBuf)>> {
        let listing = match fs::read_dir(&self.dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut entries = Vec::new();
        for path in listing {
            let path = path?.path();
            if !path.is_file() || path.extension().is_none_or(|ext| ext != "json") {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                entries.push((stem.to_string(), path));
            }
        }
        Ok(entries)
    }

    pub fn due(&self, now: u64) -> io::Result<Vec<Waiting>> {
        let mut due = Vec::new();
        for (stem, path) in self.entries()? {
            if !is_file_name(&stem) {
                let _ = fs::remove_file(&path);
                continue;
            }
            let too_big = fs::metadata(&path).is_ok_and(|meta| meta.len() > 2 * MAX_REPORT_BYTES as u64);
            let read = (!too_big)
                .then(|| fs::read(&path).ok())
                .flatten()
                .and_then(|json| serde_json::from_slice::<Waiting>(&json).ok());
            match read {
                Some(waiting) if waiting.key == stem => {
                    if waiting.next_attempt <= now {
                        due.push(waiting);
                    }
                }
                _ => {
                    eprintln!("[Stata] Unreadable waiting report {}: deleted", path.display());
                    let _ = self.remove(&stem);
                }
            }
        }
        due.sort_by_key(|waiting| waiting.next_attempt);
        Ok(due)
    }

    pub fn load(&self, waiting: &Waiting) -> io::Result<ReadReport> {
        let read = |extension: &str, cap: usize| -> io::Result<Vec<u8>> {
            let path = self.path(&waiting.key, extension)?;
            if fs::metadata(&path)?.len() > cap as u64 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "a picture over the site's cap"));
            }
            fs::read(path)
        };
        let screen_crop = match waiting.screen_crop {
            true => Some(read("png", MAX_SCREEN_CROP_BYTES)?),
            false => None,
        };
        Ok(ReadReport {
            key: waiting.key.clone(),
            report: waiting.report.clone(),
            ocr_input: read("jpg", MAX_OCR_INPUT_BYTES)?,
            screen_crop,
        })
    }

    pub fn failed_again(&self, waiting: &Waiting, error: &str, now: u64, wait: u64) -> io::Result<()> {
        let attempts = waiting.attempts.saturating_add(1);
        self.save(&Waiting {
            attempts,
            next_attempt: next_attempt(now, attempts, wait),
            last_error: error.to_string(),
            ..waiting.clone()
        })
    }

    pub fn remove(&self, key: &str) -> io::Result<()> {
        for extension in ["json", "jpg", "png", "json.tmp"] {
            match fs::remove_file(self.path(key, extension)?) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    fn trim(&self) {
        let Ok(entries) = self.entries() else { return };
        if entries.len() <= WAITING_KEEP {
            return;
        }
        let mut aged: Vec<_> = (entries.into_iter())
            .map(|(stem, path)| {
                let modified = fs::metadata(&path).and_then(|meta| meta.modified()).ok();
                (modified, stem)
            })
            .collect();
        aged.sort();
        let drop_count = aged.len() - WAITING_KEEP;
        for (_, stem) in aged.into_iter().take(drop_count) {
            if self.remove(&stem).is_err() {
                eprintln!("[Stata] Old waiting report not removed: {stem}");
            }
        }
    }

    pub fn clear(&self) -> io::Result<usize> {
        let listing = match fs::read_dir(&self.dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut deleted = 0;
        for path in listing {
            let path = path?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            let report = name.ends_with(".json");
            if !path.is_file() || ![".json", ".jpg", ".png", ".json.tmp"].iter().any(|end| name.ends_with(end)) {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) if report => deleted += 1,
                Ok(()) => {}
                Err(e) => eprintln!("[Stata] Waiting report not deleted {}: {}", path.display(), e),
            }
        }
        Ok(deleted)
    }
}
