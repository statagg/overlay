use crate::bridge::{Bridge, lock};
use bazar_core::panel::view::Mode;
use stata_client::Version;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const FIRST_ASK: Duration = Duration::from_secs(10);
const EVERY: Duration = Duration::from_secs(24 * 60 * 60);
const RETRY: Duration = Duration::from_secs(15 * 60);
const NAP: Duration = Duration::from_secs(60 * 60);
const DISMISSED_SETTING: &str = "update_dismissed";

#[derive(Default)]
pub struct Notice {
    newer: Option<Version>,
    dismissed: Option<Version>,
}

impl Notice {
    pub fn shown(&self) -> Option<&Version> {
        self.newer.as_ref().filter(|newer| self.dismissed.as_ref().is_none_or(|dismissed| dismissed < *newer))
    }

    fn learn(&mut self, latest: Version, running: &str, dismissed: Option<Version>) -> bool {
        let before = self.shown().cloned();
        self.newer = latest.newer_than(running).then_some(latest);
        self.dismissed = dismissed.max(self.dismissed.take());
        self.shown() != before.as_ref()
    }

    pub fn dismiss(&mut self) {
        let Some(version) = self.shown().cloned() else {
            return;
        };
        println!("[Update] Overlay {version} dismissed");
        if let Some(path) = bazar_core::hotkeys::settings_path()
            && let Err(e) = save_dismissed(&path, &version)
        {
            eprintln!("[Update] That {version} was dismissed isn't saved, it shows again after a restart: {e}");
        }
        self.dismissed = Some(version);
    }
}

pub fn start(bridge: Arc<Bridge>) {
    let spawned = std::thread::Builder::new().name("update".into()).spawn(move || {
        let mut due = SystemTime::now() + FIRST_ASK;
        loop {
            if let Some(nap) = wait(SystemTime::now(), &mut due) {
                std::thread::sleep(nap);
                continue;
            }
            let answered = ask(&bridge);
            due = due_after(SystemTime::now(), answered);
        }
    });
    if let Err(e) = spawned {
        eprintln!("[Update] The update check didn't start: {e}");
    }
}

fn ask(bridge: &Bridge) -> bool {
    let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => {
            println!("[Update] No runtime for the update check: {e}");
            return false;
        }
    };
    match runtime.block_on(stata_client::latest_release()) {
        Ok(latest) => {
            let running = running();
            println!("[Update] The latest release is {latest}, this overlay is {running}");
            let path = bazar_core::hotkeys::settings_path();
            let dismissed = path.as_deref().and_then(dismissed_at);
            if lock(&bridge.ui).update.learn(latest, &running, dismissed) {
                bazar_core::panel::Notifier::changed(bridge);
            }
            true
        }
        Err(why) => {
            println!("[Update] Couldn't ask GitHub for the latest release: {why}");
            false
        }
    }
}

fn wait(now: SystemTime, due: &mut SystemTime) -> Option<Duration> {
    let left = due.duration_since(now).ok().filter(|left| !left.is_zero())?;
    if left > EVERY {
        *due = now + EVERY;
    }
    Some(left.min(NAP))
}

fn due_after(asked: SystemTime, answered: bool) -> SystemTime {
    asked + if answered { EVERY } else { RETRY }
}

fn running() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

pub fn view(notice: &Notice, mode: Mode) -> Option<serde_json::Value> {
    if matches!(mode, Mode::Hidden | Mode::Loading | Mode::Failed | Mode::Toast) {
        return None;
    }
    let version = notice.shown()?;
    Some(serde_json::json!({
        "title": format!("Overlay {version} is out"),
        "buttons": [
            {"id": "update_download", "label": "Download", "hint": "Open the download page in the browser"},
            {"id": "update_dismiss", "label": "Dismiss", "hint": "Don't show this version again"},
        ],
    }))
}

pub fn download(site: Option<&str>) {
    match download_url(site) {
        Some(url) => bazar_core::panel::open_in_browser(&url),
        None => println!(
            "[Update] The site's address isn't http or https, so its download page isn't opened: {}",
            stata_client::printable(site.unwrap_or_default())
        ),
    }
}

fn download_url(site: Option<&str>) -> Option<String> {
    let site = site.unwrap_or(stata_client::PUBLIC_SITE);
    let lower = site.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then(|| format!("{site}/download"))
}

fn dismissed_at(path: &Path) -> Option<Version> {
    let object = bazar_core::hotkeys::settings_at(path).ok()??;
    Version::parse(object.get(DISMISSED_SETTING)?.as_str()?)
}

fn save_dismissed(path: &Path, version: &Version) -> Result<(), String> {
    bazar_core::captures::save_value(path, DISMISSED_SETTING, serde_json::Value::String(version.to_string()))
}
