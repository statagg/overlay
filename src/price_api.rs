use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use regex::Regex;
use stata_client::{PriceItem, PriceReply, Prices, SocketedRolls};

use crate::catalog::KnownItem;
use crate::filler::{Kind, Socketable};
use crate::pipeline::D2Item;
use crate::realm::Realm;

fn flags_of(lines: &[String]) -> (bool, bool, u32) {
    let ethereal = lines.iter().any(|l| l.starts_with("ETHEREAL ("));
    let unidentified = lines.iter().any(|l| l == "UNIDENTIFIED");
    (ethereal, unidentified, sockets_in(lines))
}

fn sockets_in(lines: &[String]) -> u32 {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^SOCKETED \((\d+)\)$").unwrap());
    lines
        .iter()
        .find_map(|l| re.captures(l).and_then(|c| c[1].parse().ok()))
        .unwrap_or(0)
}

pub fn item_block(item: &D2Item, known: Option<&KnownItem>, lines: &[String]) -> Option<PriceItem> {
    let white_base = item.rarity == "Normal" && item.base_item.is_some();
    let gear_base = white_base && is_gear_base(item);
    let template_id = known.and_then(|k| k.id).filter(|_| !white_base);
    if template_id.is_none() && !gear_base {
        return None;
    }
    Some(block(item, template_id, lines))
}

pub fn market_block(item: &D2Item, lines: &[String]) -> Option<PriceItem> {
    let affixed = matches!(item.rarity.as_str(), "Magic" | "Rare" | "Crafted");
    (affixed && item.base_item.is_some()).then(|| block(item, None, lines))
}

#[derive(Debug, PartialEq)]
pub enum SiteAsk {
    Priced(PriceItem),
    Market(PriceItem),
    Currency,
    Nothing,
}

pub fn site_ask(item: &D2Item, known: Option<&KnownItem>, lines: &[String]) -> SiteAsk {
    if let Some(block) = item_block(item, known, lines) {
        return SiteAsk::Priced(block);
    }
    if crate::stata::currency_id(item).is_some() {
        return SiteAsk::Currency;
    }
    match market_block(item, lines) {
        Some(block) => SiteAsk::Market(block),
        None => SiteAsk::Nothing,
    }
}

fn block(item: &D2Item, template_id: Option<u32>, lines: &[String]) -> PriceItem {
    let plain = item.without_filler();
    let copy = plain.as_ref().unwrap_or(item);
    let (ethereal, unidentified, sockets) = flags_of(lines);
    let (socketed, socketed_rolls) = fillers(item);
    PriceItem {
        template_id,
        catalog_id: item.catalog_id.clone(),
        name: copy.name.clone(),
        rarity: copy.rarity.clone(),
        base: copy.base_item.clone(),
        stats: copy.stats.clone(),
        defense: copy.defense,
        ethereal,
        unidentified,
        sockets,
        socketed,
        socketed_rolls,
    }
}

pub(crate) fn fillers(item: &D2Item) -> (Option<Vec<String>>, Option<Vec<Option<SocketedRolls>>>) {
    if !matches!(item.rarity.as_str(), "Unique" | "Set") {
        return (None, None);
    }
    let Some(ids) = crate::stata::socketed_ids(item) else {
        return (None, None);
    };
    let socketables = item.filler.as_ref().map_or(&[][..], |f| f.socketables());
    let rolls: Vec<Option<SocketedRolls>> = socketables.iter().map(|s| socketed_rolls(item, s)).collect();
    let rolls = (rolls.len() == ids.len() && rolls.iter().any(Option::is_some)).then_some(rolls);
    (Some(ids), rolls)
}

fn socketed_rolls(item: &D2Item, socketable: &Socketable) -> Option<SocketedRolls> {
    let mut rolls = SocketedRolls::default();
    match socketable.kind {
        Kind::Facet => {
            let attributes = crate::stata::facet_attributes(item, socketable);
            let (element, trigger) = facet_named(&socketable.name).unzip();
            rolls.element = attributes.get("element").cloned().or(element);
            rolls.trigger = attributes.get("trigger").cloned().or(trigger);
        }
        Kind::UniqueJewel => {}
        Kind::Rune | Kind::Gem | Kind::Jewel => return None,
    }
    for (line, roll) in socketable.lines.iter().zip(&socketable.rolls) {
        let (Some(text), Some(roll)) = (item.stats.get(*line), roll) else {
            continue;
        };
        let text = stata_catalog::normalize(text);
        if text.contains("TO ENEMY ") && text.ends_with(" RESISTANCE") {
            rolls.enemy_resistance = Some(roll.value);
        } else if text.ends_with(" SKILL DAMAGE") {
            rolls.skill_damage = Some(roll.value);
        }
    }
    (!rolls.is_empty()).then_some(rolls)
}

fn facet_named(name: &str) -> Option<(String, String)> {
    let (element, trigger) = name.strip_prefix("Rainbow Facet: ")?.split_once(' ')?;
    let element = element.to_ascii_lowercase();
    let trigger = trigger.to_ascii_lowercase();
    let known = matches!(element.as_str(), "fire" | "cold" | "lightning" | "poison")
        && matches!(trigger.as_str(), "death" | "level-up");
    known.then_some((element, trigger))
}

fn is_gear_base(item: &D2Item) -> bool {
    let Some(base) = item.base_item.as_deref().and_then(|name| crate::site::get()?.base_named(name)) else {
        return false;
    };
    let gear = base.types.iter().any(|t| t == "weap" || t == "armo");
    let name = stata_catalog::normalize(&item.name);
    let base_name = stata_catalog::normalize(&base.name);
    gear && (name == base_name || name.ends_with(&format!(" {base_name}")))
}

#[derive(Debug, Clone, PartialEq)]
pub enum SitePrice {
    Waiting,
    Answer(Prices),
    Unauthorized,
    Throttled(Instant),
    Unavailable(String),
    Failed(String),
}

const REFUSED: &str = "stata.gg couldn't price this item";

#[derive(Debug, Clone, PartialEq)]
pub struct PriceSlot {
    pub generation: u64,
    pub realm: Realm,
    pub price: SitePrice,
    pub body: String,
}

#[derive(Debug, Default)]
pub struct Answers {
    answers: HashMap<String, Prices>,
    pending: HashSet<String>,
    held_until: Option<Instant>,
}

impl Answers {
    pub fn before_asking(&self, body: &str, now: Instant) -> Option<SitePrice> {
        if let Some(prices) = self.answers.get(body) {
            return Some(SitePrice::Answer(prices.clone()));
        }
        if self.pending.contains(body) {
            return Some(SitePrice::Waiting);
        }
        match self.held_until {
            Some(until) if until > now => Some(SitePrice::Throttled(until)),
            _ => None,
        }
    }

    pub fn ask(&mut self, body: &str, now: Instant) -> (SitePrice, bool) {
        match self.before_asking(body, now) {
            Some(had) => (had, false),
            None => {
                self.pending.insert(body.to_string());
                (SitePrice::Waiting, true)
            }
        }
    }

    pub fn dropped(&mut self, body: &str) {
        self.pending.remove(body);
    }

    pub fn answered(&mut self, body: String, reply: PriceReply, now: Instant) -> SitePrice {
        self.pending.remove(&body);
        match reply {
            PriceReply::Answer(prices) => {
                self.answers.insert(body, prices.clone());
                SitePrice::Answer(prices)
            }
            PriceReply::Throttled(wait) => {
                let until = now + wait;
                self.held_until = Some(until);
                SitePrice::Throttled(until)
            }
            PriceReply::Unauthorized => SitePrice::Unauthorized,
            PriceReply::Unavailable(why) => SitePrice::Unavailable(why),
            PriceReply::Refused(_) => SitePrice::Unavailable(REFUSED.into()),
            PriceReply::Failed(why) => SitePrice::Failed(why),
        }
    }
}

pub fn describe(reply: &PriceReply) -> String {
    use stata_client::{ModelAnswer, printable};
    match reply {
        PriceReply::Answer(prices) => {
            let as_of = prices.as_of.as_deref().map_or("no date".to_string(), printable);
            match &prices.model {
                ModelAnswer::Priced {
                    grade,
                    x_typical,
                    copies,
                    price,
                    scale,
                    ..
                } => {
                    let runes = price.as_ref().map_or(String::new(), |p| {
                        let ber = (p.ber.filter(|_| p.rune != "Ber"))
                            .map_or(String::new(), |b| format!(" ({} Ber)", crate::amounts::significant(b)));
                        let basis = if p.basis == "current" { String::new() } else { format!(" ({})", printable(&p.basis)) };
                        format!(", ~{} {}{ber}{basis}", crate::amounts::amount(p.count), printable(&p.rune))
                    });
                    let scale = scale.as_deref().map_or(String::new(), describe_scale);
                    format!(
                        "[Price] {}, {x_typical:.2}x a typical copy{runes}{scale} ({copies} copies, as of {as_of}, {} tier)",
                        grade.as_deref().map_or("no grade".to_string(), printable),
                        printable(&prices.tier)
                    )
                }
                ModelAnswer::None { why } => format!("[Price] None: {}", printable(why)),
                ModelAnswer::Declined { why } => format!("[Price] Declined: {}", printable(why)),
            }
        }
        PriceReply::Unauthorized => "[Price] stata.gg refused the token".to_string(),
        PriceReply::Throttled(wait) => format!("[Price] Throttled for {} s", wait.as_secs()),
        PriceReply::Unavailable(why) => format!("[Price] Unavailable: {}", printable(why)),
        PriceReply::Refused(why) => format!("[Price] Refused (422): {}", printable(why)),
        PriceReply::Failed(why) => format!("[Price] Failed: {}", printable(why)),
    }
}

fn describe_scale(scale: &stata_client::PriceScale) -> String {
    use crate::amounts::{amount, significant};
    use stata_client::PriceScale;
    let at = |a: &stata_client::ScaleAnchor| format!("~{} {}", amount(a.count), stata_client::printable(&a.rune));
    match scale {
        PriceScale::Spread { ordinary, good, top, copies } => {
            let top = top.as_ref().map_or("no top".to_string(), at);
            format!(", scale {} / {} / {top} ({copies} copies)", at(ordinary), at(good))
        }
        PriceScale::Flat { ordinary, low_ber, high_ber, copies } => format!(
            ", flat at {} ({}-{} Ber, {copies} copies)",
            at(ordinary),
            significant(*low_ber),
            significant(*high_ber)
        ),
    }
}

pub fn seconds_left(until: Instant, now: Instant) -> u64 {
    let left = until.saturating_duration_since(now);
    (left + Duration::from_millis(999)).as_secs().max(1)
}
