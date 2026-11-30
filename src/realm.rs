use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

const SETTING: &str = "realm";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Realm {
    #[default]
    ScLadder,
    ScNonLadder,
    HcLadder,
    HcNonLadder,
}

impl Realm {
    pub const ALL: [Realm; 4] = [Realm::ScLadder, Realm::ScNonLadder, Realm::HcLadder, Realm::HcNonLadder];

    pub fn key(self) -> &'static str {
        match self {
            Realm::ScLadder => "sc-ladder",
            Realm::ScNonLadder => "sc-nonladder",
            Realm::HcLadder => "hc-ladder",
            Realm::HcNonLadder => "hc-nonladder",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Realm::ScLadder => "SC Ladder",
            Realm::ScNonLadder => "SC Non-Ladder",
            Realm::HcLadder => "HC Ladder",
            Realm::HcNonLadder => "HC Non-Ladder",
        }
    }

    pub fn from_key(key: &str) -> Option<Realm> {
        Realm::ALL.into_iter().find(|realm| realm.key() == key)
    }

    pub fn hardcore(self) -> bool {
        matches!(self, Realm::HcLadder | Realm::HcNonLadder)
    }

    pub fn ladder(self) -> bool {
        matches!(self, Realm::ScLadder | Realm::HcLadder)
    }

    pub fn economy(self) -> stata_client::Economy {
        stata_client::Economy {
            mode: if self.hardcore() { "hardcore" } else { "softcore" }.to_string(),
            ladder: self.ladder(),
            game: "rotw".to_string(),
        }
    }

    fn index(self) -> u8 {
        Realm::ALL.iter().position(|&r| r == self).unwrap_or(0) as u8
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn current() -> Realm {
    Realm::ALL.get(CURRENT.load(Relaxed) as usize).copied().unwrap_or_default()
}

pub fn set(realm: Realm) {
    CURRENT.store(realm.index(), Relaxed);
}

pub fn setting_in(text: &str) -> Realm {
    let object = crate::hotkeys::settings_object(text).ok();
    (object.as_ref().and_then(|object| object.get(SETTING)).and_then(Value::as_str))
        .and_then(Realm::from_key)
        .unwrap_or_default()
}

pub fn setting_at(path: &Path) -> Realm {
    let text = crate::read_small(path, crate::hotkeys::SETTINGS_MAX)
        .and_then(|bytes| String::from_utf8(bytes).ok());
    text.map_or(Realm::default(), |text| setting_in(&text))
}

pub fn take_up(path: Option<&Path>, said_before: bool) {
    let realm = path.map_or(Realm::default(), setting_at);
    let was = current();
    set(realm);
    if said_before && was == realm {
        return;
    }
    println!("[Realm] Prices asked in {}", realm.label());
}

pub fn save_setting(path: &Path, realm: Realm) -> Result<(), String> {
    crate::captures::save_value(path, SETTING, Value::String(realm.key().to_string()))
}
