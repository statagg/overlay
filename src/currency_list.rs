use crate::realm::Realm;
use stata_client::{CurrenciesReply, CurrencyList};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

#[derive(Debug)]
pub struct Values {
    ber: HashMap<String, f64>,
    pub basis: String,
}

impl Values {
    fn of_list(list: CurrencyList) -> Values {
        Values {
            ber: list.items.into_iter().map(|value| (value.item, value.ber)).collect(),
            basis: list.basis.unwrap_or_else(|| "current".to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Currency<'a> {
    Worth(f64, &'a str),
    Absent,
    Asking,
    Failed(&'a str),
    NotPaired,
}

pub fn describe(reply: &CurrenciesReply) -> String {
    use stata_client::printable;
    match reply {
        CurrenciesReply::Answer { list, .. } if list.items.is_empty() => "no values for this realm".into(),
        CurrenciesReply::Answer { list, .. } => format!(
            "{} values of {} ({})",
            list.items.len(),
            printable(list.as_of.as_deref().unwrap_or("?")),
            printable(list.basis.as_deref().unwrap_or("?"))
        ),
        CurrenciesReply::Unchanged => "unchanged".into(),
        CurrenciesReply::Unauthorized => "the token was refused".into(),
        CurrenciesReply::Throttled(wait) => format!("throttled for {} s", wait.as_secs()),
        CurrenciesReply::Unavailable(why) => format!("unavailable: {}", printable(why)),
        CurrenciesReply::Failed(why) => format!("failed: {}", printable(why)),
    }
}

pub(crate) const REFUSED: &str = "stata.gg refused the token: sign in again";
pub(crate) const PAUSED: &str = "stata.gg asked for a pause";

pub fn failure(why: &str) -> &str {
    if [REFUSED, PAUSED].contains(&why) { why } else { "stata.gg didn't answer" }
}

#[derive(Debug)]
struct Held {
    etag: Option<String>,
    values: Arc<Values>,
}

#[derive(Debug, Default)]
pub struct CurrencyLists {
    held: HashMap<&'static str, Held>,
    pending: HashSet<&'static str>,
    asked: HashSet<&'static str>,
    failed: HashMap<&'static str, String>,
    held_until: Option<Instant>,
    up: bool,
}

impl CurrencyLists {
    pub fn client(&mut self, up: bool) {
        self.up = up;
        if up {
            self.asked.clear();
            self.failed.clear();
        }
    }

    pub fn ask(&mut self, realm: Realm, now: Instant) -> Option<Option<String>> {
        let key = realm.key();
        if self.pending.contains(key) || self.held_until.is_some_and(|until| until > now) {
            return None;
        }
        if !self.asked.insert(key) {
            return None;
        }
        self.pending.insert(key);
        Some(self.held.get(key).and_then(|held| held.etag.clone()))
    }

    pub fn answered(&mut self, realm: Realm, reply: CurrenciesReply, now: Instant) {
        let key = realm.key();
        self.pending.remove(key);
        match reply {
            CurrenciesReply::Answer { list, etag } => {
                let values = Arc::new(Values::of_list(list));
                self.held.insert(key, Held { etag, values });
                self.failed.remove(key);
            }
            CurrenciesReply::Unchanged => {
                self.failed.remove(key);
            }
            CurrenciesReply::Throttled(wait) => {
                self.held_until = Some(now + wait);
                self.asked.remove(key);
                self.failed.insert(key, PAUSED.into());
            }
            CurrenciesReply::Unauthorized => {
                self.failed.insert(key, REFUSED.into());
            }
            CurrenciesReply::Unavailable(why) | CurrenciesReply::Failed(why) => {
                self.asked.remove(key);
                self.failed.insert(key, why);
            }
        }
    }

    pub fn worth(&self, realm: Realm, catalog_id: &str) -> Option<f64> {
        self.held.get(realm.key())?.values.ber.get(catalog_id).copied()
    }

    pub fn shown(&self, realm: Realm, catalog_id: &str, paired: bool) -> Currency<'_> {
        let key = realm.key();
        if let Some(held) = self.held.get(key) {
            return match self.worth(realm, catalog_id) {
                Some(ber) => Currency::Worth(ber, &held.values.basis),
                None => Currency::Absent,
            };
        }
        if !paired && !self.up {
            Currency::NotPaired
        } else if let Some(why) = self.failed.get(key) {
            Currency::Failed(why)
        } else {
            Currency::Asking
        }
    }
}
