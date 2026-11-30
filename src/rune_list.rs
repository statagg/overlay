use crate::amounts::{Piece, amount, unit_label};
use crate::currency_list::{PAUSED, REFUSED};
use crate::realm::Realm;
use stata_client::{RuneList, RunesReply};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

pub(crate) const LOWEST_UNIT_RUNE: u32 = 15;
pub(crate) const PERFECT_AMETHYST: &str = "Perfect Amethyst";
const PAYMENTS: [&str; 21] = [
    "1 Perfect Amethyst",
    "2 Perfect Amethyst",
    "3 Perfect Amethyst",
    "1 Lem",
    "1 Pul",
    "1 Um",
    "1 Mal",
    "1 Ist",
    "1 Gul",
    "Ist + Mal",
    "1 Vex",
    "Vex + Ist",
    "1 Ohm",
    "Ohm + Ist",
    "1 Lo",
    "1 Sur",
    "Lo + Ohm",
    "1 Ber",
    "1 Jah",
    "Jah + Ber",
    "2 Jah",
];

#[derive(Clone, Debug)]
pub struct RuneTable {
    pub economy: String,
    pub date: String,
    pub last_season: bool,
    pub ist_bu: f64,
    pub ber_bu: f64,
    pub pa_bu: Option<f64>,
    pub runes: Vec<RunePrice>,
}

#[derive(Clone, Debug)]
pub struct RunePrice {
    pub name: String,
    pub number: u32,
    pub bu: f64,
    pub trades: u32,
}

impl RuneTable {
    pub fn in_ist(&self, rune: &RunePrice) -> String {
        amount(rune.bu / self.ist_bu)
    }

    pub fn in_ber(&self, rune: &RunePrice) -> String {
        amount(rune.bu / self.ber_bu)
    }

    pub fn in_pa(&self, rune: &RunePrice) -> Option<String> {
        self.pa_bu.map(|pa| amount(rune.bu / pa))
    }

    pub fn in_ber_of(&self, name: &str) -> Option<f64> {
        let worth = match name {
            PERFECT_AMETHYST => self.pa_bu,
            _ => self.runes.iter().find(|r| r.name == name).map(|r| r.bu),
        };
        worth.map(|w| w / self.ber_bu).filter(|w| w.is_finite() && *w > 0.0)
    }

    pub fn ladder(&self) -> Ladder {
        Ladder::new(|name| self.in_ber_of(name))
    }

    pub fn of_list(list: &RuneList, economy: &str) -> Option<RuneTable> {
        let worth = |name: &str| list.rates.iter().find(|r| r.name == name).map(|r| r.ber);
        let mut runes: Vec<RunePrice> = (crate::wiki::RUNES.iter().enumerate())
            .filter_map(|(i, name)| {
                Some(RunePrice {
                    name: (*name).to_string(),
                    number: i as u32 + 1,
                    bu: worth(name)?,
                    trades: 0,
                })
            })
            .collect();
        runes.reverse();
        Some(RuneTable {
            economy: economy.to_string(),
            date: list.as_of.clone().unwrap_or_default(),
            last_season: list.last_season(),
            ist_bu: worth("Ist")?,
            ber_bu: worth("Ber")?,
            pa_bu: worth(PERFECT_AMETHYST),
            runes,
        })
    }
}

impl RunePrice {
    pub fn is_thin(&self) -> bool {
        self.number < LOWEST_UNIT_RUNE
    }

    pub fn paid_in_pa(&self) -> bool {
        self.number <= LOWEST_UNIT_RUNE
    }
}

pub(crate) fn price_pieces(price: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (i, part) in price.split(" + ").enumerate() {
        if i > 0 {
            pieces.push(Piece::Text(" + ".to_string()));
        }
        match part.split_once(' ') {
            Some((count, name)) if count.parse::<f64>().is_ok() => {
                pieces.push(Piece::Text(format!("{} ", count)));
                pieces.push(Piece::Unit(name.to_string()));
            }
            _ => pieces.push(Piece::Unit(part.to_string())),
        }
    }
    pieces
}

#[derive(Clone, Debug, Default)]
pub struct Ladder {
    steps: Vec<(&'static str, f64)>,
    jah: Option<f64>,
}

impl Ladder {
    pub fn new(worth: impl Fn(&str) -> Option<f64>) -> Self {
        let mut steps: Vec<(&'static str, f64)> = (PAYMENTS.iter())
            .filter_map(|&payment| {
                let mut sum = 0.0;
                for part in payment.split(" + ") {
                    let (count, name) = match part.split_once(' ') {
                        Some((count, name)) if count.parse::<f64>().is_ok() => {
                            (count.parse::<f64>().ok()?, name)
                        }
                        _ => (1.0, part),
                    };
                    sum += count * worth(name).filter(|&w| w > 0.0)?;
                }
                Some((payment, sum))
            })
            .collect();
        steps.sort_by(|a, b| a.1.total_cmp(&b.1));
        Ladder {
            steps,
            jah: worth("Jah").filter(|&w| w > 0.0),
        }
    }

    pub fn payment(&self, x: f64) -> Option<String> {
        let &(_, top) = self.steps.last()?;
        if let Some(jah) = self.jah.filter(|_| x > top) {
            return Some(format!("{} Jah", (x / jah).round().max(2.0)));
        }
        if x <= 0.0 {
            return Some(self.steps[0].0.to_string());
        }
        let off = |w: f64| (x / w).ln().abs();
        (self.steps.iter())
            .min_by(|a, b| off(a.1).total_cmp(&off(b.1)))
            .map(|&(payment, _)| payment.to_string())
    }

    pub fn pieces(&self, x: f64) -> Option<Vec<Piece>> {
        let mut pieces = price_pieces(&self.payment(x)?);
        match pieces.first_mut() {
            Some(Piece::Text(count)) => count.insert(0, '~'),
            _ => pieces.insert(0, Piece::Text("~".to_string())),
        }
        Some(pieces)
    }

    pub fn text(&self, x: f64) -> Option<String> {
        let text: String = (self.pieces(x)?.into_iter())
            .map(|p| match p {
                Piece::Text(text) => text,
                Piece::Unit(name) => unit_label(&name),
            })
            .collect();
        Some(text)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Runes<'a> {
    Table(&'a RuneTable),
    Empty,
    Asking,
    Failed(&'a str),
    NotPaired,
}

impl<'a> Runes<'a> {
    pub fn why(&self) -> &'a str {
        match self {
            Runes::Table(_) => "",
            Runes::Empty => "stata.gg has none for this realm",
            Runes::Asking => "asking stata.gg for them",
            Runes::Failed(why) => crate::currency_list::failure(why),
            Runes::NotPaired => "not paired with stata.gg",
        }
    }
}

pub fn describe(reply: &RunesReply) -> String {
    use stata_client::printable;
    match reply {
        RunesReply::Answer { list, .. } if list.rates.is_empty() => "no rates for this realm".into(),
        RunesReply::Answer { list, .. } => format!(
            "{} rates of {} ({})",
            list.rates.len(),
            printable(list.as_of.as_deref().unwrap_or("?")),
            printable(list.basis.as_deref().unwrap_or("?"))
        ),
        RunesReply::Unchanged => "unchanged".into(),
        RunesReply::Unauthorized => "the token was refused".into(),
        RunesReply::Throttled(wait) => format!("throttled for {} s", wait.as_secs()),
        RunesReply::Unavailable(why) => format!("unavailable: {}", printable(why)),
        RunesReply::Failed(why) => format!("failed: {}", printable(why)),
    }
}

#[derive(Debug)]
struct Held {
    etag: Option<String>,
    table: Option<Arc<RuneTable>>,
}

#[derive(Debug, Default)]
pub struct RuneLists {
    held: HashMap<&'static str, Held>,
    pending: HashSet<&'static str>,
    asked: HashSet<&'static str>,
    failed: HashMap<&'static str, String>,
    held_until: Option<Instant>,
    up: bool,
}

impl RuneLists {
    pub fn client(&mut self, up: bool) {
        self.up = up;
        if up {
            self.asked.clear();
            self.failed.clear();
        }
    }

    pub fn ask(&mut self, realm: Realm, again: bool, now: Instant) -> Option<Option<String>> {
        let key = realm.key();
        if self.pending.contains(key) || self.held_until.is_some_and(|until| until > now) {
            return None;
        }
        if !again && self.asked.contains(key) {
            return None;
        }
        self.asked.insert(key);
        self.pending.insert(key);
        Some(self.held.get(key).and_then(|held| held.etag.clone()))
    }

    pub fn answered(&mut self, realm: Realm, reply: RunesReply, now: Instant) {
        let key = realm.key();
        self.pending.remove(key);
        match reply {
            RunesReply::Answer { list, etag } => {
                let table = RuneTable::of_list(&list, realm.label()).map(Arc::new);
                self.held.insert(key, Held { etag, table });
                self.failed.remove(key);
            }
            RunesReply::Unchanged => {
                self.failed.remove(key);
            }
            RunesReply::Throttled(wait) => {
                self.held_until = Some(now + wait);
                self.asked.remove(key);
                self.failed.insert(key, PAUSED.into());
            }
            RunesReply::Unauthorized => {
                self.failed.insert(key, REFUSED.into());
            }
            RunesReply::Unavailable(why) | RunesReply::Failed(why) => {
                self.asked.remove(key);
                self.failed.insert(key, why);
            }
        }
    }

    pub fn shown(&self, realm: Realm, paired: bool) -> Runes<'_> {
        let key = realm.key();
        match self.held.get(key) {
            Some(Held { table: Some(table), .. }) => return Runes::Table(table),
            Some(Held { table: None, .. }) => return Runes::Empty,
            None => {}
        }
        if !paired && !self.up {
            Runes::NotPaired
        } else if let Some(why) = self.failed.get(key) {
            Runes::Failed(why)
        } else {
            Runes::Asking
        }
    }
}
