use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Instant;

use chrono::{DateTime, Utc};
use regex::Regex;
use stata_client::{CurrencyPart, Market, MarketReply};

use crate::amounts::{Piece, amount, significant};
use crate::pipeline::D2Item;
use crate::rune_list::{Ladder, RuneTable};

pub const NO_ASKS: &str = "No listings like this on stata.gg yet";
pub const NO_SALES: &str = "No sales like this on stata.gg yet";

pub const NEAREST: &str = "Other items: their other stats set what they paid";

const ASK_LOW: f64 = 0.8;
const ASK_HIGH: f64 = 1.25;

pub fn confidence_level(trades: u32) -> u8 {
    match trades {
        0 => 1,
        1..=2 => 2,
        3..=7 => 3,
        _ => 4,
    }
}

pub fn confidence(level: u8, trades: u32) -> String {
    let word = match level {
        4 => "High",
        3 => "Medium",
        2 => "Low",
        _ => "No",
    };
    format!("{} confidence, {} trade{}", word, trades, if trades == 1 { "" } else { "s" })
}

#[derive(Debug, Clone, PartialEq)]
pub enum SiteMarket {
    Waiting,
    Answer(Box<Market>),
    Missing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MarketSlot {
    pub generation: u64,
    pub market: SiteMarket,
    pub body: String,
}

#[derive(Debug, Default)]
pub struct Markets {
    answers: HashMap<String, Market>,
    pending: HashSet<String>,
    held_until: Option<Instant>,
}

impl Markets {
    pub fn ask(&mut self, body: &str, now: Instant) -> (SiteMarket, bool) {
        if let Some(market) = self.answers.get(body) {
            return (SiteMarket::Answer(Box::new(market.clone())), false);
        }
        if self.pending.contains(body) {
            return (SiteMarket::Waiting, false);
        }
        if self.held_until.is_some_and(|until| until > now) {
            return (SiteMarket::Missing, false);
        }
        self.pending.insert(body.to_string());
        (SiteMarket::Waiting, true)
    }

    pub fn dropped(&mut self, body: &str) {
        self.pending.remove(body);
    }

    pub fn forget(&mut self, body: &str) {
        self.answers.remove(body);
    }

    pub fn answered(&mut self, body: String, reply: MarketReply, now: Instant) -> SiteMarket {
        self.pending.remove(&body);
        match reply {
            MarketReply::Answer(market) => {
                self.answers.insert(body, (*market).clone());
                SiteMarket::Answer(market)
            }
            MarketReply::Throttled(wait) => {
                self.held_until = Some(now + wait);
                SiteMarket::Missing
            }
            MarketReply::Unauthorized | MarketReply::Unavailable(_) | MarketReply::Failed(_) => SiteMarket::Missing,
        }
    }
}

pub fn describe(reply: &MarketReply) -> String {
    use stata_client::printable;
    match reply {
        MarketReply::Answer(market) => {
            let median = market.summary.as_ref().map_or(String::new(), |s| {
                let unit = market.unit.as_deref().map_or("no unit".to_string(), currency_name);
                format!(", median {} {} of {}", significant(s.median), printable(&unit), s.n)
            });
            let matched = (market.matched.as_ref()).map_or(String::new(), |m| format!(" ({})", printable(&m.text)));
            let sales = if market.nearest { "nearest sales" } else { "sales" };
            format!("[Market] {} asks, {} {sales}{median}{matched}", market.asks.len(), market.sales.len())
        }
        MarketReply::Unauthorized => "[Market] stata.gg refused the token".to_string(),
        MarketReply::Throttled(wait) => format!("[Market] Throttled for {} s", wait.as_secs()),
        MarketReply::Unavailable(why) => format!("[Market] Unavailable: {}", printable(why)),
        MarketReply::Failed(why) => format!("[Market] Failed: {}", printable(why)),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Block {
    pub why: Option<&'static str>,
    pub header: Option<String>,
    pub note: Option<&'static str>,
    pub paid: Option<Vec<Piece>>,
    pub labels: Vec<String>,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub date: String,
    pub amount: Option<String>,
    pub price: Vec<Piece>,
    pub values: Vec<Option<String>>,
    pub others: Option<String>,
    pub sold: bool,
    pub value: Option<f64>,
    pub relists: u32,
    pub oldest: Option<String>,
    pub up: Option<TimeUp>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Blocks {
    pub open: Block,
    pub ask_vs_paid: Option<Vec<Piece>>,
    pub sold: Block,
}

pub fn blocks(market: &Market, currency: Option<&str>, item: &D2Item, now: DateTime<Utc>, whole: Option<&RuneTable>) -> Blocks {
    let header = market.matched.as_ref().map(|m| m.text.clone()).filter(|t| !t.trim().is_empty());
    let whole = whole.and_then(|table| Whole::of(market, table));
    let rolled = rolled(item);
    let values = |lines: &[String]| -> Vec<Option<String>> {
        let lines: Vec<(String, &String)> = lines.iter().map(|l| (wording(l), l)).collect();
        (rolled.iter())
            .map(|stat| {
                let (_, line) = lines.iter().find(|(words, _)| *words == stat.wording)?;
                numbers(line).get(stat.number).map(|(_, n)| n.to_string())
            })
            .collect()
    };
    let unit = valuer(market, currency);
    let nearest = market.nearest;
    let mut open_rows: Vec<Row> = (market.asks.iter())
        .map(|ask| {
            let mut price = if ask.prices.is_empty() {
                vec![Piece::Text("make an offer".into())]
            } else {
                alternatives(&ask.prices)
            };
            let each = ask.price_unit == "each" && ask.quantity > 1;
            if each && !ask.prices.is_empty() {
                price.push(Piece::Text(" each".into()));
            }
            let relists = ask.relisted.as_ref().map_or(0, |r| r.count.saturating_sub(1));
            Row {
                date: ask.listed_at.as_deref().map_or_else(String::new, |at| age(at, now)),
                amount: lot(ask.quantity, each),
                price,
                values: values(&ask.lines),
                others: None,
                sold: false,
                value: ask.value,
                relists,
                oldest: (ask.relisted.as_ref())
                    .and_then(|r| r.oldest_listed_at.as_deref())
                    .filter(|_| relists > 0)
                    .map(|at| age(at, now)),
                up: None,
            }
        })
        .collect();
    let mut sold_rows: Vec<Row> = (market.sales.iter())
        .map(|sale| {
            let each = sale.price_unit == "each" && sale.quantity > 1;
            let price = match &sale.paid {
                Some(paid) => parts(paid),
                None if sale.prices.is_empty() => vec![Piece::Text("price unknown".into())],
                None if sale.prices.len() == 1 => alternatives(&sale.prices),
                None => [vec![Piece::Text("one of ".into())], alternatives(&sale.prices)].concat(),
            };
            Row {
                date: day(&sale.sold_at),
                amount: lot(sale.quantity, each && sale.paid.is_none()),
                price,
                values: values(&sale.lines),
                others: if nearest {
                    let signed = |line: &String| match line.starts_with(['+', '-']) {
                        true => line.clone(),
                        false => format!("+ {line}"),
                    };
                    (!sale.others.is_empty()).then(|| sale.others.iter().map(signed).collect::<Vec<_>>().join(", "))
                } else {
                    None
                },
                sold: true,
                value: sale.value,
                relists: 0,
                oldest: None,
                up: (sale.listed_at.as_deref().and_then(utc))
                    .zip(utc(&sale.sold_at))
                    .map(|(listed, sold)| TimeUp::new(listed, sold, !sale.listed_reliable)),
            }
        })
        .collect();
    let open_labels = columns(&rolled, &mut open_rows);
    let sold_labels = columns(&rolled, &mut sold_rows);
    let summary = market.summary.as_ref().filter(|_| !nearest);
    let paid = summary.and_then(|summary| {
        let dates = if day(&summary.from) == day(&summary.to) {
            day(&summary.from)
        } else {
            format!("{}–{}", day(&summary.from), day(&summary.to))
        };
        let of = format!(" of {} sale{}, {dates}", summary.n, if summary.n == 1 { "" } else { "s" });
        let mut pieces = vec![Piece::Text("median ".into())];
        let written = (summary.median_sale.as_ref()).filter(|_| whole.is_some());
        match (&unit, written) {
            (_, Some(sale)) => {
                if let [one] = sale.paid.as_slice()
                    && one.qty == 1.0
                {
                    pieces.push(Piece::Text("1 ".into()));
                }
                pieces.extend(parts(&sale.paid));
            }
            (Some(unit), None) => pieces.extend(unit.of(summary.median)),
            (None, None) => pieces.extend(parts(&summary.median_sale.as_ref()?.paid)),
        }
        pieces.push(Piece::Text(of));
        let ends = (whole.as_ref()).and_then(|whole| Some((whole.pieces(summary.q1?)?, whole.pieces(summary.q3?)?)));
        if let Some((low, high)) = ends {
            pieces.push(Piece::Text(" · middle half ".into()));
            pieces.extend(low);
            pieces.push(Piece::Text(" – ".into()));
            pieces.extend(high);
        } else if let (Some(unit), Some(q1), Some(q3)) = (&unit, summary.q1, summary.q3) {
            pieces.push(Piece::Text(format!(" · middle half ~{}–{} ", amount(q1 / unit.worth), amount(q3 / unit.worth))));
            pieces.push(Piece::Unit(unit.name.clone()));
        }
        Some(pieces)
    });
    let ask_vs_paid = match (&unit, market.asks.first().and_then(|a| a.value), summary) {
        (Some(unit), Some(cheapest), Some(summary)) => {
            let ratio = cheapest / summary.median;
            let reading = if ratio < ASK_LOW {
                ": well under what sold: the market is falling, or that copy differs"
            } else if ratio <= ASK_HIGH {
                ": about what sold: the fair buy"
            } else {
                ": nothing listed near what sold: wait, or offer the paid price"
            };
            let mut pieces = vec![Piece::Text("Cheapest ask ".into())];
            match whole.as_ref().and_then(|_| cheapest_written(market)) {
                Some(written) => pieces.extend(written),
                None => pieces.extend(unit.of(cheapest)),
            }
            pieces.push(Piece::Text(format!(", {}× the paid median{reading}", significant(ratio))));
            Some(pieces)
        }
        _ => None,
    };
    Blocks {
        open: Block {
            why: open_rows.is_empty().then_some(NO_ASKS),
            header: header.clone(),
            note: None,
            paid: None,
            labels: open_labels,
            rows: open_rows,
        },
        ask_vs_paid,
        sold: Block {
            why: sold_rows.is_empty().then_some(NO_SALES),
            header,
            note: nearest.then_some(NEAREST),
            paid,
            labels: sold_labels,
            rows: sold_rows,
        },
    }
}

struct Rolled {
    wording: String,
    number: usize,
    label: String,
}

fn rolled(item: &D2Item) -> Vec<Rolled> {
    (item.stats.iter().zip(&item.rolls))
        .filter_map(|(line, roll)| {
            let roll = roll.filter(|r| r.max > r.min)?;
            Some(Rolled {
                wording: wording(line),
                number: numbers(line).iter().filter(|(start, _)| *start < roll.span.0).count(),
                label: label(line),
            })
        })
        .collect()
}

fn columns(rolled: &[Rolled], rows: &mut [Row]) -> Vec<String> {
    let kept: Vec<usize> = (0..rolled.len()).filter(|&i| rows.iter().any(|row| row.values[i].is_some())).collect();
    for row in rows.iter_mut() {
        row.values = kept.iter().map(|&i| row.values[i].take()).collect();
    }
    kept.iter().map(|&i| rolled[i].label.clone()).collect()
}

fn number_pattern() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\d+(?:\.\d+)?").unwrap())
}

fn numbers(line: &str) -> Vec<(usize, &str)> {
    number_pattern().find_iter(line).map(|m| (m.start(), m.as_str())).collect()
}

fn wording(line: &str) -> String {
    folded(&number_pattern().replace_all(line, "#"))
}

fn label(line: &str) -> String {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"(?i)[+-]?\d+(?:\.\d+)?%?|[+%]|\((?:\w+ Only|Any Class)\)").unwrap());
    let stripped = re.replace_all(line, " ");
    let mut words: Vec<&str> = stripped.split_whitespace().collect();
    if words.first().is_some_and(|w| w.eq_ignore_ascii_case("to")) {
        words.remove(0);
    }
    if words.len() > 1 && words.last().is_some_and(|w| w.eq_ignore_ascii_case("by")) {
        words.pop();
    }
    if line.chars().any(|c| c.is_lowercase()) {
        return words.join(" ");
    }
    const SMALL: [&str; 8] = ["to", "of", "the", "by", "vs.", "per", "on", "and"];
    (words.iter().enumerate())
        .map(|(i, word)| {
            let lower = word.to_lowercase();
            if i > 0 && SMALL.contains(&lower.as_str()) {
                return lower;
            }
            let mut chars = lower.chars();
            chars.next().map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

struct Valuer {
    name: String,
    worth: f64,
}

impl Valuer {
    fn of(&self, value: f64) -> [Piece; 2] {
        [Piece::Text(format!("~{} ", amount(value / self.worth))), Piece::Unit(self.name.clone())]
    }
}

fn valuer(market: &Market, currency: Option<&str>) -> Option<Valuer> {
    let unit = market.unit.as_deref()?;
    let named = |name: &str| {
        (market.values.iter())
            .find(|(id, _)| currency_name(id) == name)
            .map(|(_, &worth)| Valuer { name: name.to_string(), worth })
    };
    currency.and_then(named).or_else(|| named("Ber")).or_else(|| {
        Some(Valuer {
            name: currency_name(unit),
            worth: market.values.get(unit).copied().unwrap_or(1.0),
        })
    })
}

struct Whole {
    ladder: Ladder,
    unit_in_ber: f64,
}

impl Whole {
    fn of(market: &Market, table: &RuneTable) -> Option<Whole> {
        let unit = market.unit.as_deref()?;
        let unit_in_ber = table.in_ber_of(&currency_name(unit)).or_else(|| {
            let (_, ber) = market.values.iter().find(|(id, _)| currency_name(id) == "Ber")?;
            Some(1.0 / ber)
        })?;
        Some(Whole { ladder: table.ladder(), unit_in_ber })
    }

    fn pieces(&self, value: f64) -> Option<Vec<Piece>> {
        self.ladder.pieces(value * self.unit_in_ber)
    }
}

fn cheapest_written(market: &Market) -> Option<Vec<Piece>> {
    let ask = market.asks.first()?;
    let unit = market.unit.as_deref();
    let worth = |group: &Vec<CurrencyPart>| -> Option<f64> {
        (group.iter())
            .map(|part| {
                let own = (Some(part.currency.as_str()) == unit).then_some(1.0);
                Some(part.qty * market.values.get(&part.currency).copied().or(own)?)
            })
            .sum()
    };
    let group = (ask.prices.iter())
        .filter_map(|group| Some((group, worth(group)?)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(group, _)| group)
        .or_else(|| ask.prices.first())?;
    let each = ask.price_unit == "each" && ask.quantity > 1;
    let mut pieces: Vec<Piece> = lot(ask.quantity, each).map(Piece::Text).into_iter().collect();
    pieces.extend(parts(group));
    Some(pieces)
}

fn lot(quantity: u32, each: bool) -> Option<String> {
    (quantity > 1).then(|| format!("{quantity}× {}", if each { "at " } else { "for " }))
}

fn folded(line: &str) -> String {
    line.split_whitespace().collect::<Vec<_>>().join(" ").to_uppercase()
}

fn alternatives(groups: &[Vec<CurrencyPart>]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (i, group) in groups.iter().enumerate() {
        if i > 0 {
            pieces.push(Piece::Text(" or ".into()));
        }
        pieces.extend(parts(group));
    }
    pieces
}

fn parts(parts: &[CurrencyPart]) -> Vec<Piece> {
    let mut pieces = Vec::new();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            pieces.push(Piece::Text(" + ".into()));
        }
        if part.qty != 1.0 {
            pieces.push(Piece::Text(format!("{} ", amount(part.qty))));
        }
        pieces.push(Piece::Unit(currency_name(&part.currency)));
    }
    pieces
}

pub fn currency_name(id: &str) -> String {
    if let Some(item) = crate::site::get().and_then(|site| site.item(id)) {
        return item.name.strip_suffix(" Rune").unwrap_or(&item.name).to_string();
    }
    let tail = id.rsplit(':').next().unwrap_or(id);
    let tail = tail.strip_prefix("rune-").unwrap_or(tail);
    let tail = tail.strip_prefix("gem-").unwrap_or(tail);
    (tail.split('-'))
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or(String::new(), |c| c.to_uppercase().collect::<String>() + chars.as_str())
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn utc(at: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(at).ok().map(|t| t.with_timezone(&Utc))
}

fn day(at: &str) -> String {
    utc(at).map_or_else(|| at.to_string(), |t| t.format("%d/%m").to_string())
}

pub(crate) fn age(at: &str, now: DateTime<Utc>) -> String {
    let Some(then) = utc(at) else {
        return String::new();
    };
    match (now - then).num_minutes().max(0) {
        0 => "<1 m".to_string(),
        m => span(m),
    }
}

fn span(minutes: i64) -> String {
    match minutes {
        m if m < 60 => format!("{} m", m),
        m if m < 48 * 60 => format!("{} h", m / 60),
        m => format!("{} d", m / (24 * 60)),
    }
}

const INSTANT_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct TimeUp {
    pub text: String,
    pub instant: bool,
    pub uncertain: bool,
    pub hint: String,
}

impl TimeUp {
    pub fn new(posted: DateTime<Utc>, sold: DateTime<Utc>, uncertain: bool) -> TimeUp {
        let secs = (sold - posted).num_seconds().max(0);
        let instant = secs < INSTANT_SECS;
        let mut text = if instant { "instant".to_string() } else { span(secs / 60) };
        let mut hint = if instant {
            "Sold within a minute of listing: likely agreed elsewhere and listed only to close it"
                .to_string()
        } else {
            format!("Up {} before the offer was accepted", text)
        };
        if uncertain {
            text.push('?');
            hint.push_str(". Not sure yet: the newest sales' posting times aren't reliable yet");
        }
        TimeUp {
            text,
            instant,
            uncertain,
            hint,
        }
    }

    pub fn dim(&self) -> bool {
        self.instant || self.uncertain
    }
}
