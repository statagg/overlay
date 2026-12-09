use super::{
    Ask, FONT_SCALE_MAX, FONT_SCALE_MIN, ListSlot, ListStatus, Phase, Section, Settings, SignIn, Skin, State, Tone,
};
use stata_client::Outcome;
use stata_client::pairing::Ended;
use crate::amounts::{self, Piece};
use crate::catalog::{StatRoll, range_text};
use crate::filler;
use crate::hotkeys::{self, Action};
use crate::market_api::{MarketSlot, SiteMarket};
use crate::pipeline::D2Item;
use crate::price_api::{self, PriceSlot, SitePrice};
use crate::rune_list::{Ladder, RuneTable};
use crate::wiki;
use serde::Serialize;
use stata_client::{FilledPrice, ModelAnswer, PriceScale, RunePrice, ScaleAnchor};
use std::collections::HashMap;
use std::collections::HashSet;
use std::sync::OnceLock;
use std::time::Instant;

pub const PANEL_WIDTH: f32 = 440.0;
const PANEL_SHARE: f32 = 0.45;
pub const ICONS_DIR: &str = "data/icons";

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Hidden,
    Loading,
    Item,
    Wiki,
    Failed,
    Toast,
}

#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Ink {
    #[default]
    Text,
    Muted,
    Gold,
    Good,
    Error,
    Stat,
    Range,
    Low,
    Unique,
    Rune,
}

impl Ink {
    fn is_text(&self) -> bool {
        *self == Ink::Text
    }
}

impl From<Tone> for Ink {
    fn from(tone: Tone) -> Ink {
        match tone {
            Tone::Muted => Ink::Muted,
            Tone::Gold => Ink::Gold,
            Tone::Good => Ink::Good,
            Tone::Error => Ink::Error,
        }
    }
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Ink::is_text")]
    pub ink: Ink,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub strong: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub dim: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub gap: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub part: Option<&'static str>,
}

impl Run {
    pub fn new(text: impl Into<String>) -> Run {
        Run {
            text: text.into(),
            ..Run::default()
        }
    }

    pub(crate) fn ink(mut self, ink: Ink) -> Run {
        self.ink = ink;
        self
    }

    fn strong(mut self) -> Run {
        self.strong = true;
        self
    }

    fn gap(mut self) -> Run {
        self.gap = true;
        self
    }

    fn hint(mut self, hint: impl Into<String>) -> Run {
        self.hint = Some(hint.into());
        self
    }

    fn part(mut self, part: &'static str) -> Run {
        self.part = Some(part);
        self
    }

    fn unit(name: &str, text: String) -> Run {
        let icon = icon_key(name);
        Run {
            hint: icon.is_some().then(|| name.to_string()),
            icon,
            ..Run::new(text)
        }
    }

    pub(crate) fn piece(piece: Piece) -> Run {
        match piece {
            Piece::Text(text) => Run::new(text),
            Piece::Unit(name) => Run::unit(&name, amounts::unit_label(&name)),
        }
    }
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub runs: Vec<Run>,
    #[serde(skip_serializing_if = "is_false")]
    pub two: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<&'static str>,
    #[serde(skip_serializing_if = "is_false")]
    pub small: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<RollMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bar: Option<Box<PriceBar>>,
}

impl Line {
    pub(crate) fn new(runs: Vec<Run>) -> Line {
        Line {
            runs,
            ..Line::default()
        }
    }

    fn text(text: impl Into<String>, ink: Ink) -> Line {
        Line::new(vec![Run::new(text).ink(ink)])
    }

    pub(crate) fn small(mut self) -> Line {
        self.small = true;
        self
    }

    pub(crate) fn kind(mut self, kind: &'static str) -> Line {
        self.kind = Some(kind);
        self
    }

    fn of((text, tone): (String, Tone)) -> Line {
        Line::text(text, tone.into())
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Button {
    pub id: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub latched: bool,
    pub hint: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Button>,
    #[serde(skip_serializing_if = "is_false")]
    pub apart: bool,
}

impl Button {
    pub(crate) fn new(id: &'static str, enabled: bool, latched: bool, hint: impl Into<String>) -> Button {
        Button {
            id,
            text: None,
            enabled,
            latched,
            hint: hint.into(),
            label: None,
            choices: Vec::new(),
            children: Vec::new(),
            apart: false,
        }
    }

    pub(crate) fn text(mut self, text: impl Into<String>) -> Button {
        self.text = Some(text.into());
        self
    }

    pub(crate) fn label(mut self, label: impl Into<String>) -> Button {
        self.label = Some(label.into());
        self
    }

    fn choices(mut self, choices: Vec<&'static str>) -> Button {
        self.choices = choices;
        self
    }

    fn children(mut self, children: Vec<Button>) -> Button {
        self.children = children;
        self
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PanelView {
    pub mode: Mode,
    pub generation: u64,
    pub font_scale: f32,
    pub skin: Skin,
    pub width: Option<f32>,
    pub buttons: Vec<Button>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<ItemView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wiki: Option<WikiView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub status: Vec<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pairing: Option<PairingView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub report: Option<ReportView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub footer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub toast: Option<ToastView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_tz: Option<NextTzView>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ReportView {
    pub title: &'static str,
    pub intro: &'static str,
    pub goes: Vec<String>,
    pub note: Option<String>,
    pub note_hint: &'static str,
    pub buttons: Vec<Button>,
}

impl ReportView {
    fn of(slot: &ListSlot) -> ReportView {
        let capture = &slot.capture;
        let record = capture.record.as_ref();
        let lines = capture.lines.iter().filter(|line| !line.text.trim().is_empty()).count();
        let mut goes = vec![
            format!("The tooltip picture the overlay read ({}×{})", capture.crop.width(), capture.crop.height()),
            format!("What was read: {lines} lines and the overlay's parse"),
        ];
        if let Some(record) = record {
            let hdr = record.hdr == Some(true);
            let mut display = format!("Display: HDR {}", if hdr { "on" } else { "off" });
            let setting = |key: &str| record.game.as_ref().and_then(|game| game.get(key)).map(|v| v.to_string());
            if let Some(white) = record.paper_white_nits.map(|nits| format!("{nits:.0}")).or_else(|| setting("PaperWhiteNits").filter(|_| hdr)) {
                display += &format!(", paper white {white}");
            }
            if let Some(gamma) = setting("Gamma").filter(|_| !hdr) {
                display += &format!(", brightness {gamma}");
            }
            display += &format!(", {}×{}", record.frame.w, record.frame.h);
            goes.push(display);
            if hdr {
                goes.push("The screen's crop of the tooltip (HDR)".to_string());
            }
        }
        match &slot.status {
            ListStatus::Done(Outcome::Refused { message, .. }) => {
                goes.push(format!("Why stata.gg refused its listing: {message}"))
            }
            ListStatus::Done(Outcome::Sent { .. }) => goes.push("Its listing on stata.gg".to_string()),
            _ => {}
        }
        goes.push(format!("The overlay's version, {}", env!("CARGO_PKG_VERSION")));
        let note = slot.report.note.clone();
        let mut buttons = vec![Button::new(
            "report_paste",
            true,
            false,
            "Your note from the clipboard: copy it first (at most 500 characters)",
        )
        .label("Paste note")];
        if !note.is_empty() {
            buttons.push(Button::new("report_clear", true, false, "Remove the note").label("Clear note"));
        }
        buttons.push(
            Button::new("report_send", slot.report.can_send(), false, "Send this report to stata.gg")
                .label("Send"),
        );
        buttons.push(Button::new("report_cancel", true, false, "Close without sending").label("Cancel"));
        ReportView {
            title: "Report this read",
            intro: "Sends this read to stata.gg, so a misread can be reproduced and fixed:",
            goes,
            note: (!note.is_empty()).then_some(note),
            note_hint: "A note is optional: copy it, then Paste note",
            buttons,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ToastView {
    pub id: String,
    pub title: &'static str,
    pub zones: Vec<String>,
    pub when: String,
    pub sound: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct NextTzView {
    pub text: String,
    pub title: String,
}

const STARRED: &str = "★ ";

fn clock<Tz: chrono::TimeZone>(at: chrono::DateTime<chrono::Utc>, local: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    at.with_timezone(local).format("%H:%M").to_string()
}

fn zone_line(zone: &stata_client::TzZone) -> String {
    match zone.act {
        Some(act) => format!("Act {act}: {}", zone.name),
        None => zone.name.clone(),
    }
}

pub fn toast_view<Tz: chrono::TimeZone>(
    alert: &stata_client::TzAlert,
    settings: &Settings,
    now: chrono::DateTime<chrono::Utc>,
    local: &Tz,
) -> ToastView
where
    Tz::Offset: std::fmt::Display,
{
    let when = if alert.starts_at <= now {
        "now".to_string()
    } else {
        format!("at {}", clock(alert.starts_at, local))
    };
    let star = if alert.starred && !settings.tz_favs_only { STARRED } else { "" };
    ToastView {
        id: alert.id.clone(),
        title: "Next terror zone",
        zones: (alert.zones.iter())
            .map(|zone| format!("{star}{}", zone_line(zone)))
            .collect(),
        when,
        sound: settings.tz_sound,
    }
}

pub fn next_tz_view<Tz: chrono::TimeZone>(alert: &stata_client::TzAlert, local: &Tz) -> NextTzView
where
    Tz::Offset: std::fmt::Display,
{
    let at = clock(alert.starts_at, local);
    let zones: Vec<String> = alert.zones.iter().map(zone_line).collect();
    NextTzView {
        text: format!("Next TZ: {} at {at}", alert.names()),
        title: format!("Next terror zone at {at}: {}", zones.join(", ")),
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PairingView {
    pub button: &'static str,
    pub hint: &'static str,
    pub enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live: Option<LiveCode>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct LiveCode {
    pub code: String,
    pub waiting: &'static str,
    pub check: &'static str,
    pub help: &'static str,
    pub copy: &'static str,
    pub copy_hint: &'static str,
    pub copied: &'static str,
    pub prompt: &'static str,
    pub link: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
}

impl PairingView {
    pub fn of(sign_in: &SignIn) -> PairingView {
        PairingView {
            button: "Sign in",
            hint: "Opens stata.gg in your browser: sign in (a link by email, no password) and approve this overlay.",
            enabled: !sign_in.issue.busy(),
            status: sign_in_line(sign_in).map(Line::of),
            live: sign_in.code.as_ref().map(|code| {
                let link = code.url.split_once("://").map_or(code.url.as_str(), |(_, rest)| rest);
                LiveCode {
                    code: code.code.clone(),
                    waiting: "Finish signing in in your browser.",
                    check: "When the site asks you to approve, check it shows",
                    help: "Browser didn't open?",
                    copy: "Copy to clipboard",
                    copy_hint: "Copy the code",
                    copied: "Copied",
                    prompt: "Enter the code at",
                    link: link.to_string(),
                    expires: (!code.expires.is_empty())
                        .then(|| format!("Code valid until {}", code.expires)),
                }
            }),
        }
    }
}

fn sign_in_line(sign_in: &SignIn) -> Option<(String, Tone)> {
    match (&sign_in.issue, &sign_in.ended) {
        (Ask::Busy, _) => Some(("Getting a code…".to_string(), Tone::Muted)),
        (Ask::Failed(why), _) => Some((format!("No code: {why}"), Tone::Error)),
        (Ask::Idle, Some(Ended::Expired)) => Some((
            "The code expired. Press Sign in for a new one.".to_string(),
            Tone::Gold,
        )),
        (Ask::Idle, Some(Ended::Stopped(why))) => Some((
            format!("The code stopped working ({why}). Press Sign in for a new one."),
            Tone::Gold,
        )),
        (Ask::Idle, None) => None,
    }
}

pub const OPEN_STATA_HINT: &str = "Open stata.gg in the browser, signed in";

pub fn web_login_line(web_login: &Ask) -> Option<(String, Tone)> {
    match web_login {
        Ask::Idle => None,
        Ask::Busy => Some(("Opening stata.gg…".to_string(), Tone::Muted)),
        Ask::Failed(why) => Some((format!("stata.gg not opened: {why}"), Tone::Error)),
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct ItemView {
    pub name: String,
    pub rarity: Rarity,
    pub subtitle: Vec<Run>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub basics: Option<Line>,
    pub stats: Vec<Stat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub market: Option<MarketView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub open: Option<TradesView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sold: Option<TradesView>,
    pub folded: Vec<Section>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Rarity {
    Unique,
    Set,
    Rare,
    Magic,
    Craft,
    Plain,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Stat {
    pub runs: Vec<Run>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roll: Option<RollMark>,
}

#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
pub struct RollMark {
    pub at: f32,
    pub in_tier: f32,
    pub from: f32,
    pub to: f32,
    pub ink: Ink,
    pub min: u32,
    pub max: u32,
}

impl RollMark {
    fn of(roll: StatRoll, ink: Ink) -> RollMark {
        let place = |value: u32, lo: u32, hi: u32| {
            if hi > lo {
                (value.clamp(lo, hi) - lo) as f32 / (hi - lo) as f32
            } else {
                1.0
            }
        };
        let (min, max) = match roll.best {
            Some(best) => (best.lowest.min(roll.min), best.max.max(roll.max)),
            None => (roll.min, roll.max),
        };
        let (from, to) = if max > min {
            (place(roll.min, min, max), place(roll.max, min, max))
        } else {
            (0.0, 1.0)
        };
        RollMark {
            at: place(roll.value, min, max),
            in_tier: place(roll.value, roll.min, roll.max),
            from,
            to,
            ink: roll_ink(roll).unwrap_or(ink),
            min,
            max,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct MarketView {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confidence: Option<String>,
    pub level: u8,
    pub lines: Vec<Line>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct PriceBar {
    pub left: f64,
    pub right: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tick: Option<BarMark>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub range: Option<BarRange>,
    pub dots: Vec<BarDot>,
    pub runes: Vec<BarRune>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BarMark {
    pub at: f64,
    pub ber: f64,
    pub hint: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BarRange {
    pub from: f64,
    pub to: f64,
    pub lo: f64,
    pub hi: f64,
    pub hint: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BarDot {
    pub at: f64,
    pub ber: f64,
    pub count: usize,
    pub hint: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BarRune {
    pub at: f64,
    pub name: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TradesView {
    pub title: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paid: Option<Line>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labels: Option<String>,
    pub rows: Vec<TradeLine>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct TradeLine {
    pub date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub amount: Option<String>,
    pub price: Vec<Run>,
    pub values: Vec<Run>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub others: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub sold: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up: Option<Run>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relist: Option<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct WikiView {
    pub title: &'static str,
    pub about: &'static str,
    pub tabs: Vec<Tab>,
    pub pages: Vec<Tab>,
    pub classes: Vec<Tab>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub picker: Option<Picker>,
    pub blocks: Vec<Block>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Tab {
    pub label: String,
    pub index: usize,
    #[serde(skip_serializing_if = "is_false")]
    pub latched: bool,
    pub enabled: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub rule: bool,
}

impl Tab {
    fn new(label: impl Into<String>, index: usize, latched: bool, enabled: bool) -> Tab {
        Tab {
            label: label.into(),
            index,
            latched,
            enabled,
            rule: false,
        }
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Picker {
    pub base: &'static str,
    pub open: bool,
    pub bands: Vec<Tab>,
    pub columns: Vec<BaseColumn>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct BaseColumn {
    pub heading: &'static str,
    pub bases: Vec<Tab>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Block {
    Heading { text: String },
    Line { line: Line },
    Recipe {
        name: String,
        ingredients: Line,
        #[serde(skip_serializing_if = "Option::is_none")]
        result: Option<String>,
    },
    Table {
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        head: Vec<Run>,
        rows: Vec<Vec<Run>>,
        #[serde(skip_serializing_if = "is_false")]
        wide: bool,
    },
    Odds { rows: Vec<Odds> },
    Columns { columns: Vec<Column> },
    Picker,
    Space { size: f32 },
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Odds {
    pub label: String,
    pub share: f32,
    pub percent: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Column {
    pub share: f32,
    pub blocks: Vec<Block>,
}

#[derive(Default)]
pub struct Local {
    pub wiki: bool,
    pub picking_base: bool,
    pub wink: Option<u64>,
}

const WINK: &str = "Moo! You found MooAmp. Switch back in ⋯ › Skin.";

const WIRTS_LEG: &str = "Wirt's Leg";

impl Local {
    pub fn follow(&mut self, s: &State, settings: &mut Settings) {
        if self.leg_finds(s, settings) {
            settings.save();
        }
        match s.phase {
            Phase::Wiki => self.wiki = true,
            Phase::Done { .. } => {}
            _ => self.wiki = false,
        }
        if !(self.wiki && settings.wiki_sockets()) {
            self.picking_base = false;
        }
    }

    pub fn find_mooamp(&mut self, generation: u64, settings: &mut Settings) -> bool {
        let found = settings.find_mooamp();
        if found {
            self.wink = Some(generation);
        }
        found
    }

    fn leg_finds(&mut self, s: &State, settings: &mut Settings) -> bool {
        let Phase::Done { item, .. } = &s.phase else {
            return false;
        };
        let leg = item.base_item.as_deref() == Some(WIRTS_LEG) || item.name == WIRTS_LEG;
        leg && self.find_mooamp(s.generation, settings)
    }
}

#[derive(Clone, Copy)]
pub struct Caps {
    pub can_list: bool,
    pub screen_width: f32,
    pub in_game: bool,
}

pub fn view(s: &State, settings: &Settings, local: &Local, caps: &Caps) -> PanelView {
    let scale = settings.font_scale;
    let now = chrono::Utc::now();
    let alone = s.toast_alone(settings.pinned, caps.in_game);
    let mode = match &s.phase {
        _ if alone => Mode::Toast,
        Phase::Working { .. } => Mode::Loading,
        Phase::Failed { .. } => Mode::Failed,
        Phase::Wiki => Mode::Wiki,
        Phase::Done { .. } if local.wiki => Mode::Wiki,
        Phase::Done { .. } => Mode::Item,
        Phase::Hidden | Phase::Capturing => Mode::Hidden,
    };
    let full = (PANEL_WIDTH * scale).min(caps.screen_width * PANEL_SHARE);
    let width = match (&s.phase, mode) {
        (Phase::Working { anchor: None }, _) => None,
        (_, Mode::Toast) => None,
        _ => Some(full),
    };
    let shown = match &s.phase {
        Phase::Done { item, .. } => Some(item.as_ref()),
        _ => None,
    };
    let open = matches!(mode, Mode::Item | Mode::Wiki | Mode::Failed);
    let mut panel = PanelView {
        mode,
        generation: s.generation,
        font_scale: scale,
        skin: settings.skin,
        width,
        buttons: Vec::new(),
        item: None,
        wiki: None,
        message: None,
        status: Vec::new(),
        pairing: (s.sign_in.as_ref())
            .filter(|_| !caps.can_list && open)
            .map(PairingView::of),
        report: None,
        footer: None,
        toast: (s.toast())
            .filter(|_| !matches!(mode, Mode::Hidden | Mode::Loading))
            .map(|toast| toast_view(&toast.alert, settings, now, &chrono::Local)),
        next_tz: (s.next_tz(now))
            .filter(|_| settings.tz_footer && open)
            .map(|alert| next_tz_view(alert, &chrono::Local)),
    };
    if mode == Mode::Toast {
        return panel;
    }

    let slot = (s.listing.as_ref()).filter(|slot| slot.generation == s.generation);
    let list_line = slot.and_then(|slot| slot.status.text()).map(Line::of);
    let report_line = slot.and_then(|slot| slot.report.status.text()).map(Line::of);
    let web_login = web_login_line(&s.web_login).map(Line::of);

    match &s.phase {
        Phase::Failed { message } => panel.message = Some(message.clone()),
        Phase::Wiki | Phase::Done { .. } if mode == Mode::Wiki => {
            panel.wiki = Some(wiki_view(settings, local, s));
            panel.status.extend(list_line);
            panel.status.extend(report_line);
            panel.status.extend(web_login);
            let close = hotkeys::label(Action::Close);
            panel.footer = Some(if matches!(s.phase, Phase::Wiki) {
                format!("{close}: hide · {} over an item: its price", hotkeys::label(Action::Evaluate))
            } else {
                format!("{close}: hide · Book: back to the item")
            });
        }
        Phase::Done { item, .. } => {
            let mut shown = item_view(item, settings);
            let runes = rune_table(s);
            let whole = runes.filter(|_| settings.payable);
            let market = match s.market() {
                Some(MarketSlot { market: SiteMarket::Answer(market), .. }) => {
                    let currency = match s.price().map(|slot| &slot.price) {
                        Some(SitePrice::Answer(prices)) => match &prices.model {
                            ModelAnswer::Priced { price: Some(price), .. } => Some(price.rune.as_str()),
                            _ => None,
                        },
                        _ => None,
                    };
                    let blocks = crate::market_api::blocks(market, currency, item, chrono::Utc::now(), whole);
                    Some((market.as_ref(), blocks))
                }
                _ => None,
            };
            if let Some(slot) = s.price() {
                let white_base = item.rarity == "Normal" && item.base_item.is_some();
                let market = market.as_ref().map(|(market, blocks)| (*market, &blocks.sold));
                shown.market = site_market_view(slot, market, runes, whole, item.filler.as_ref(), white_base, settings.verbose, Instant::now());
            }
            if s.price().is_none()
                && let Some(id) = crate::stata::currency_id(item)
            {
                let realm = crate::realm::current();
                let value = s.currency_lists.shown(realm, &id, s.paired);
                shown.market = Some(currency_view(value, &id, realm.label(), whole));
            }
            if let Some((market, blocks)) = market {
                (shown.open, shown.sold) = site_trades(market, blocks, settings);
            }
            panel.item = Some(shown);
            panel.status.extend(list_line);
            panel.status.extend(report_line);
            panel.status.extend(web_login);
            panel.report = slot.filter(|slot| slot.report.dialog && caps.can_list).map(ReportView::of);
        }
        _ => {}
    }
    if local.wink == Some(s.generation) {
        panel.status.insert(0, Line::of((WINK.to_string(), Tone::Good)));
    }

    if matches!(mode, Mode::Item | Mode::Wiki) {
        let list = (shown.is_some() && caps.can_list)
            .then(|| slot.is_some_and(|slot| slot.status.can_send()));
        let stata = caps.can_list.then(|| !s.web_login.busy());
        panel.buttons = buttons(settings, local.wiki, shown.is_some(), list, stata);
        if caps.can_list {
            let on = settings.auto_reports;
            let hint = if on {
                "Also send reads that fail or have unknown lines (on): a listing stata.gg refuses, or a read with lines it can't match, goes as a report on its own"
            } else {
                "Also send reads that fail or have unknown lines: a listing stata.gg refuses, or a read with lines it can't match, goes as a report on its own"
            };
            let switch = Button::new("auto_reports", true, on, hint).label("Also send reads that fail or have unknown lines");
            let at = panel.buttons.iter().position(|b| b.id == "copy").unwrap_or(panel.buttons.len());
            panel.buttons.insert(at, switch);
        }
        if shown.is_some() && caps.can_list {
            let can = slot.is_some_and(|slot| slot.report.can_send());
            let hint = if can {
                "Report this read to stata.gg: the tooltip picture, what was read and the display settings, for a misread to be fixed"
            } else {
                "Report this read: sent already, being sent, or no picture of it"
            };
            let at = panel.buttons.iter().position(|b| b.id == "auto_reports").unwrap_or(panel.buttons.len());
            panel.buttons.insert(at, Button::new("report", can, false, hint).label("Report this read"));
        }
        let switches = {
            let shown = s.rune_lists.shown(crate::realm::current(), s.paired);
            let why = (!matches!(shown, crate::rune_list::Runes::Table(_))).then(|| shown.why());
            vec![whole_runes(settings, why)]
        };
        if let Some(at) = panel.buttons.iter().position(|b| b.id == "skin") {
            for (i, button) in switches.into_iter().enumerate() {
                panel.buttons.insert(at + 1 + i, button);
            }
        }
    }
    panel
}

pub fn whole_runes(settings: &Settings, why: Option<&str>) -> Button {
    let on = settings.payable && why.is_none();
    let hint = match why {
        Some(why) => format!("Prices in whole runes: \"~1 Um\" instead of \"~0.58 Mal\"; no rune prices to round by ({why})"),
        None if on => "Prices in whole runes (on): as people really pay, \"~1 Um\" instead of \"~0.58 Mal\"".to_string(),
        None => "Prices in whole runes: \"~1 Um\" instead of \"~0.58 Mal\", the median a real trade".to_string(),
    };
    Button::new("payable", why.is_none(), on, hint).text("~1").label("Whole runes")
}

fn tz_menu(settings: &Settings) -> Button {
    let notify = settings.tz_notify;
    let toggle = |id, enabled, on: bool, label: &str, about: &str| {
        let state = if on { " (on)" } else { "" };
        Button::new(id, enabled, on, format!("{label}{state}: {about}")).label(label)
    };
    Button::new(
        "tz",
        true,
        false,
        "Terror zones: the toast when a zone is next, its sound, and the next zone in the footer",
    )
    .label("Terror zones")
    .children(vec![
        toggle(
            "tz_notify",
            true,
            notify,
            "Notifications",
            "a toast over the game when a terror zone is next",
        ),
        toggle(
            "tz_sound",
            notify,
            settings.tz_sound,
            "Sound",
            "a short chime with the toast",
        ),
        toggle(
            "tz_favs_only",
            notify,
            settings.tz_favs_only,
            "Favourites only",
            "only the zones you starred on stata.gg; off, every next terror zone",
        ),
        toggle(
            "tz_footer",
            true,
            settings.tz_footer,
            "Next zone in footer",
            "the panel's footer shows the next terror zone and its time",
        ),
    ])
}

fn buttons(settings: &Settings, wiki: bool, has_item: bool, list: Option<bool>, stata: Option<bool>) -> Vec<Button> {
    let scale = settings.font_scale;
    let mut buttons = vec![
        Button::new(
            "book",
            has_item,
            wiki,
            if wiki {
                "Back to the item"
            } else {
                "Mini wiki: FCR, FHR, FBR breakpoints, the act 2 mercenary's weapons and the Horadric Cube"
            },
        )
        .label(if wiki { "Back to the item" } else { "Mini wiki" }),
        Button::new("minus", scale > FONT_SCALE_MIN + 0.01, false, "Smaller font")
            .label("Smaller font"),
        Button::new("plus", scale < FONT_SCALE_MAX - 0.01, false, "Larger font")
            .label("Larger font"),
        Button::new(
            "skin",
            true,
            false,
            format!("Skin: {} (click: pick another)", settings.skin.name()),
        )
        .text(
            (settings.skins().iter().position(|&s| s == settings.skin).unwrap_or(0) + 1)
                .to_string(),
        )
        .label(format!("Skin: {}", settings.skin.name()))
        .choices(settings.skins().iter().map(|s| s.name()).collect()),
        Button::new(
            "verbose",
            true,
            settings.verbose,
            if settings.verbose {
                "Details (on): under the price, the scale of what copies sell for, or the copy's grade where there is no scale"
            } else {
                "Details: the scale of what copies sell for, or the copy's grade where there is no scale (on the price's hover while off)"
            },
        )
        .label("Details"),
        Button::new(
            "fixed",
            true,
            settings.fixed_position,
            if settings.fixed_position {
                "Fixed position (on): the panel always shows where you left it; drag it to move it"
            } else {
                "Fixed position: the panel shows beside the item's tooltip"
            },
        )
        .label("Fixed position"),
        Button::new(
            "copy_tooltip",
            true,
            settings.copy_with_tooltip,
            if settings.copy_with_tooltip {
                "Copy with tooltip (on): the copied picture takes in the item's tooltip as well as the panel"
            } else {
                "Copy with tooltip: the copied picture also takes in the item's tooltip"
            },
        )
        .label("Copy with tooltip"),
        tz_menu(settings),
    ];
    buttons.push(
        Button::new(
            "sold",
            true,
            settings.show_sold,
            if settings.show_sold {
                "Hide the confirmed trades"
            } else {
                "Confirmed trades: what similar items sold for"
            },
        )
        .label("Confirmed trades"),
    );
    buttons.push(
        Button::new(
            "open",
            true,
            settings.show_open,
            if settings.show_open {
                "Hide the open listings"
            } else {
                "For sale now: open listings of similar items"
            },
        )
        .text("?")
        .label("Open listings"),
    );
    if let Some(can_send) = list {
        buttons.push(
            Button::new(
                "list",
                can_send,
                false,
                if can_send {
                    "List on stata.gg"
                } else {
                    "stata.gg: being sent or sent already"
                },
            )
            .label("List on stata.gg"),
        );
    }
    if let Some(can_ask) = stata {
        buttons.push(Button::new("stata", can_ask, false, OPEN_STATA_HINT).label("Open stata"));
    }
    let copy_hint = if settings.copy_with_tooltip && !settings.fixed_position {
        "Copy a picture of the item's tooltip and the panel to the clipboard"
    } else {
        "Copy a picture of the panel to the clipboard"
    };
    buttons.push(Button::new("copy", true, false, copy_hint).label("Copy picture"));
    let pinned = settings.pinned;
    let mut pin = Button::new(
        "pin",
        true,
        pinned,
        if pinned {
            "Unpin: the panel hides when the game isn't in front"
        } else {
            "Pin: keep the panel on top when you switch away from the game"
        },
    )
    .label(if pinned { "Unpin" } else { "Pin" });
    pin.apart = true;
    buttons.push(pin);
    let close = format!("Close ({})", hotkeys::label(Action::Close));
    buttons.push(Button::new("close", true, false, close).label("Close"));
    buttons
}

fn rarity(rarity: &str) -> Rarity {
    let r = rarity.to_lowercase();
    if r.contains("unique") || r.contains("runeword") {
        Rarity::Unique
    } else if r.contains("set") {
        Rarity::Set
    } else if r.contains("rare") {
        Rarity::Rare
    } else if r.contains("magic") {
        Rarity::Magic
    } else if r.contains("craft") || r.contains("rune") {
        Rarity::Craft
    } else {
        Rarity::Plain
    }
}

fn rarity_tag(rarity: &str) -> Option<&'static str> {
    ["Unique", "Runeword", "Set", "Rare", "Magic", "Crafted", "Rune"]
        .into_iter()
        .find(|word| *word == rarity)
}

fn roll_ink(roll: StatRoll) -> Option<Ink> {
    if roll.value < roll.min || roll.value > roll.max {
        None
    } else if roll.value == roll.max && roll.higher_tier().is_none() {
        Some(Ink::Good)
    } else if roll.value == roll.min && roll.min < roll.max {
        Some(Ink::Low)
    } else {
        Some(Ink::Range)
    }
}

pub fn item_view(item: &D2Item, settings: &Settings) -> ItemView {
    let white = item.rarity == "Normal";
    let superior = white && item.name.starts_with("Superior ");
    let eth = white && item.stats.iter().any(|s| s.to_uppercase().starts_with("ETHEREAL ("));
    let word = match () {
        _ if superior && eth => "Ethereal Superior".to_string(),
        _ if superior => "Superior".to_string(),
        _ if eth => "Ethereal".to_string(),
        _ if white => "White".to_string(),
        _ => item.rarity.clone(),
    };
    let mut subtitle = vec![Run {
        part: rarity_tag(&item.rarity).map(|_| "tag"),
        ..Run::new(word)
    }];
    let guess = (item.catalog_id.is_some() && item.unidentified())
        .then_some(item.base_item.as_ref())
        .flatten();
    let name = guess.unwrap_or(&item.name);
    if guess.is_some() {
        subtitle.push(Run::new("Unidentified"));
    }
    let padded = |s: &str| format!(" {} ", s.to_uppercase());
    let named = |base: &&String| padded(name).contains(&padded(base));
    subtitle.extend(item.base_item.as_ref().filter(|b| !named(b)).map(Run::new));
    subtitle.extend(item.base_tier.as_ref().map(Run::new));
    subtitle.extend((item.max_sockets).map(|n| Run::new(format!("max {} sockets", n))));
    if guess.is_some() {
        subtitle.push(Run {
            dim: true,
            ..Run::new(format!("likely {}", item.name))
        });
    }

    let mut basics: Vec<Run> = Vec::new();
    let add = |basics: &mut Vec<Run>, text: String| {
        if !basics.is_empty() {
            basics.push(Run::new(" · ").part("sep"));
        }
        basics.push(Run::new(text));
    };
    let mut defense_roll = None;
    if let Some(def) = item.defense {
        match item.defense_roll {
            Some(roll) => {
                add(&mut basics, "Defense ".to_string());
                basics.push(
                    Run::new(def.to_string())
                        .ink(roll_ink(roll).unwrap_or_default())
                        .part("n"),
                );
                basics.push(
                    Run::new(format!("({}-{})", roll.min, roll.max))
                        .ink(Ink::Range)
                        .gap()
                        .part("rng"),
                );
                if let Some(under) = item.defense_base {
                    basics.push(
                        Run::new(format!("base {}", under))
                            .ink(Ink::Muted)
                            .gap()
                            .part("note"),
                    );
                }
                defense_roll = Some(RollMark::of(roll, Ink::Text));
            }
            None => {
                add(&mut basics, format!("Defense {}", def));
                if let Some(base) = item.base_defense {
                    basics.push(Run::new("base ").ink(Ink::Muted).gap());
                    basics.push(
                        Run::new(base.value.to_string())
                            .ink(roll_ink(base).unwrap_or_default())
                            .part("n"),
                    );
                    basics.push(
                        Run::new(format!("({}-{})", base.min, base.max))
                            .ink(Ink::Range)
                            .gap()
                            .part("rng"),
                    );
                    if let Some(ed) = item.superior_ed {
                        basics.push(
                            Run::new(format!("Superior +{}% · perfect", ed))
                                .ink(Ink::Muted)
                                .gap()
                                .part("superior"),
                        );
                    }
                    defense_roll = Some(RollMark::of(base, Ink::Text));
                }
            }
        }
    }

    let stats = (filler::shown_stats(item).into_iter())
        .map(|shown| {
            let mut stat = if shown.socketed.is_empty() {
                stat_line(item, &shown.text, shown.roll)
            } else {
                socketed_line(&shown.text, &shown.socketed)
            };
            if shown.filler {
                for run in stat.runs.iter_mut().filter(|r| r.ink == Ink::Stat) {
                    run.ink = Ink::Muted;
                }
            }
            if item.is_superior_ed(&shown.text) {
                for run in stat.runs.iter_mut().filter(|r| r.ink == Ink::Stat) {
                    run.ink = Ink::Muted;
                }
                stat.runs.push(Run::new("(base)").ink(Ink::Muted).gap().part("note"));
            }
            if let Some(hint) = shown.hint {
                let at = (stat.runs.iter()).position(|r| r.part == Some("n")).unwrap_or(0);
                if let Some(run) = stat.runs.get_mut(at) {
                    run.hint = Some(hint);
                }
            }
            stat
        })
        .collect();

    ItemView {
        name: name.clone(),
        rarity: rarity(&item.rarity),
        subtitle,
        basics: (!basics.is_empty()).then(|| Line {
            roll: defense_roll,
            ..Line::new(basics)
        }),
        stats,
        market: None,
        open: None,
        sold: None,
        folded: settings.folded.clone(),
    }
}

fn stat_line(item: &D2Item, stat: &str, roll: Option<StatRoll>) -> Stat {
    let plain = || Stat {
        runs: vec![Run::new(stat).ink(Ink::Stat)],
        roll: None,
    };
    let Some(roll) = roll.filter(|r| !r.fixed()) else {
        return plain();
    };
    let (start, end) = roll.span;
    let (Some(before), Some(number), Some(after)) =
        (stat.get(..start), stat.get(start..end), stat.get(end..))
    else {
        return plain();
    };
    let mark = RollMark::of(roll, Ink::Stat);
    let parts = [
        (before, Ink::Stat, None),
        (number, mark.ink, Some("n")),
        (after, Ink::Stat, None),
    ];
    let mut runs: Vec<Run> = (parts.into_iter())
        .filter(|(text, _, _)| !text.is_empty())
        .map(|(text, ink, part)| Run {
            part,
            ..Run::new(text).ink(ink)
        })
        .collect();
    runs.push(
        Run::new(format!("({})", range_text(roll.min, roll.max)))
            .ink(Ink::Range)
            .gap()
            .part("rng"),
    );
    let note = if let Some(sunder) = wiki::latent(&item.name).filter(|s| s.is_penalty(roll)) {
        Some(Run::new(format!("renewed {}%", sunder.renewed())).ink(Ink::Muted))
    } else if let Some(best) = roll.higher_tier() {
        Some(
            Run::new(format!("best {} {}", range_text(best.min, best.max), best.affix))
                .ink(Ink::Muted),
        )
    } else {
        (roll.best.filter(|_| roll.top_tier()))
            .map(|best| Run::new(format!("top tier {}", best.rolled_as)).ink(Ink::Good))
    };
    runs.extend(note.map(|note| note.gap().part("note")));
    Stat {
        runs,
        roll: Some(mark),
    }
}

fn socketed_line(text: &str, names: &[String]) -> Stat {
    let head = text.split_once(": ").map_or(text, |(head, _)| head);
    let mut runs = vec![Run::new(format!("{}: ", head)).ink(Ink::Stat)];
    let mut distinct: Vec<&str> = Vec::new();
    for name in names {
        if !distinct.contains(&name.as_str()) {
            distinct.push(name);
        }
    }
    for (i, name) in distinct.iter().enumerate() {
        if i > 0 {
            runs.push(Run::new(", ").ink(Ink::Stat));
        }
        let count = names.iter().filter(|n| n.as_str() == *name).count();
        let icon = socketable_icon(name);
        let text = if count > 1 {
            format!("{}x {}", count, name)
        } else {
            name.to_string()
        };
        runs.push(Run {
            hint: icon.is_some().then(|| name.to_string()),
            icon,
            ..Run::new(text).ink(socket_ink(name))
        });
    }
    Stat { runs, roll: None }
}

pub fn socket_ink(name: &str) -> Ink {
    if name.ends_with(" Rune") {
        Ink::Rune
    } else if name.starts_with("Rainbow Facet: ")
        || WARLOCK_JEWELS.iter().any(|(family, _)| name.starts_with(*family))
    {
        Ink::Unique
    } else {
        Ink::Stat
    }
}

const WARLOCK_JEWELS: [(&str, &str); 3] = [
    ("Defender's ", "defenders_jewel"),
    ("Guardian's ", "guardians_jewel"),
    ("Protector's ", "protectors_jewel"),
];

fn socketable_icon(name: &str) -> Option<String> {
    if let Some(rune) = name.strip_suffix(" Rune") {
        return icon_key(rune);
    }
    match WARLOCK_JEWELS.iter().find(|(family, _)| name.starts_with(*family)) {
        Some((_, icon)) => icon_key(icon),
        None => icon_key(name),
    }
}

fn price_row(parts: impl Iterator<Item = (Piece, bool)>) -> Line {
    let runs = parts
        .map(|(piece, strong)| Run {
            strong,
            dim: !strong,
            ..Run::piece(piece)
        })
        .collect();
    Line::new(runs).kind("price")
}

fn on_hint(row: &mut Line, line: &Line) {
    let text: String = line.runs.iter().map(|r| r.text.as_str()).collect();
    let hint = row.hint.get_or_insert_with(String::new);
    if !hint.is_empty() {
        hint.push('\n');
    }
    hint.push_str(&text);
}

fn hint_text(pieces: Vec<Piece>) -> String {
    pieces.into_iter().map(|piece| Run::piece(piece).text).collect()
}

#[allow(clippy::too_many_arguments)]
fn site_market_view(
    slot: &PriceSlot,
    market: Option<(&stata_client::Market, &crate::market_api::Block)>,
    runes: Option<&RuneTable>,
    whole: Option<&RuneTable>,
    filler: Option<&filler::Filler>,
    white_base: bool,
    verbose: bool,
    now: Instant,
) -> Option<MarketView> {
    let muted = |text: String, hint: Option<String>| Line {
        hint,
        ..Line::text(text, Ink::Muted)
    };
    let bar = |price: Option<&RunePrice>, sum: Option<&ScaleAnchor>| {
        market.and_then(|(market, sold)| site_bar(market, sold, price, sum, runes, whole))
    };
    let mut title_note = None;
    let mut confidence = None;
    let lines = match &slot.price {
        SitePrice::Waiting => vec![muted("Asking stata.gg for the price…".into(), None).kind("waiting")],
        SitePrice::Answer(prices) => match &prices.model {
            ModelAnswer::Priced {
                grade,
                x_typical,
                price,
                scale,
                filled,
                ..
            } => {
                let sum = filled.as_ref().and_then(|f| f.sum.as_ref());
                let bar = bar(price.as_ref(), sum);
                let (mut lines, note) = answer_lines(grade.as_deref(), *x_typical, price.as_ref(), whole, scale.as_deref(), bar, white_base, verbose);
                if let (Some(filled), Some(row)) = (filled, lines.first_mut()) {
                    let lead = filler.and_then(filler::Filler::without).map(|w| lead_in(&w, false));
                    let reading = filler.map_or(&[][..], |f| f.socketables());
                    for line in filled_lines(filled, reading, lead, whole.map(RuneTable::ladder).as_ref()) {
                        on_hint(row, &line);
                    }
                }
                title_note = note;
                confidence = market.map(|(market, _)| {
                    let trades = (market.summary.as_ref()).filter(|_| !market.nearest).map_or(0, |s| s.n);
                    let level = crate::market_api::confidence_level(trades);
                    (crate::market_api::confidence(level, trades), level)
                });
                lines
            }
            ModelAnswer::Declined { why } => {
                let line = muted(
                    format!("No price: {}", declined_words(why)),
                    Some("The item is known, but this copy can't be priced yet".to_string()),
                );
                [Some(line), bar(None, None)].into_iter().flatten().collect()
            }
            ModelAnswer::None { .. } => Vec::new(),
        },
        SitePrice::Unauthorized => vec![muted("No price: stata.gg refused the token".into(), None)],
        SitePrice::Throttled(until) => {
            let left = price_api::seconds_left(*until, now);
            let end = chrono::Local::now() + chrono::Duration::seconds(left as i64);
            vec![muted(
                "Prices: too many asks, try again shortly".into(),
                Some(format!(
                    "stata.gg asked for a pause: no price is asked before {}",
                    end.format("%H:%M:%S")
                )),
            )]
        }
        SitePrice::Unavailable(why) => vec![muted(
            "No price right now: stata.gg didn't answer".into(),
            Some(why.clone()),
        )],
        SitePrice::Failed(why) => vec![muted(format!("No price: {why}"), None)],
    };
    let (confidence, level) = confidence.unzip();
    (!lines.is_empty()).then(|| MarketView {
        title: format!("Market, {}", slot.realm.label()),
        title_note,
        confidence,
        level: level.unwrap_or(0),
        lines,
    })
}

fn currency_view(value: crate::currency_list::Currency<'_>, catalog_id: &str, realm: &str, whole: Option<&RuneTable>) -> MarketView {
    use crate::currency_list::Currency;
    use crate::rune_list::PERFECT_AMETHYST;
    let muted = |text: &str, hint: Option<&str>| Line {
        hint: hint.map(str::to_string),
        ..Line::text(text, Ink::Muted)
    };
    let itself = |payment: &str| match payment.strip_prefix("1 ") {
        Some(PERFECT_AMETHYST) => catalog_id == "misc:gem-perfect-amethyst",
        Some(rune) => (catalog_id.strip_prefix("misc:rune-")).is_some_and(|id| id.eq_ignore_ascii_case(rune)),
        None => false,
    };
    let mut title_note = "per unit";
    let line = match value {
        Currency::Worth(ber, basis) => {
            let price = RunePrice {
                rune: "Ber".to_string(),
                count: ber,
                ber: None,
                basis: basis.to_string(),
            };
            let whole = whole.filter(|table| {
                let payment = table.ladder().payment(ber);
                (table.in_ber_of(PERFECT_AMETHYST)).is_some_and(|floor| ber >= floor)
                    && payment.is_some_and(|payment| !itself(&payment))
            });
            if price.last_season() {
                title_note = "per unit, from last season's sales";
            }
            Line {
                hint: Some("One unit's worth in this realm: a stack is worth this times its count".to_string()),
                ..price_row(rune_parts(&price, whole).into_iter())
            }
        }
        Currency::Asking => muted("Asking stata.gg for its value…", None).kind("waiting"),
        Currency::Absent => muted("No value for this realm", Some("stata.gg has none for this item in this realm")),
        Currency::Failed(why) => {
            muted(&format!("No value right now: {}", crate::currency_list::failure(why)), Some(why))
        }
        Currency::NotPaired => muted("No value: not paired with stata.gg", None),
    };
    MarketView {
        title: format!("Market, {realm}"),
        title_note: Some(title_note.to_string()),
        confidence: None,
        level: 0,
        lines: vec![line],
    }
}

fn site_bar(
    market: &stata_client::Market,
    sold: &crate::market_api::Block,
    price: Option<&RunePrice>,
    sum: Option<&ScaleAnchor>,
    runes: Option<&RuneTable>,
    whole: Option<&RuneTable>,
) -> Option<Line> {
    use crate::market_api::currency_name;
    if market.nearest {
        return None;
    }
    let unit = market.unit.as_deref()?;
    let mut worths: HashMap<String, f64> = (market.values.iter())
        .filter(|(_, worth)| **worth > 0.0)
        .map(|(id, worth)| (currency_name(id), *worth))
        .collect();
    worths.entry(currency_name(unit)).or_insert(1.0);
    let ber = worths.get("Ber").copied().or_else(|| {
        let in_ber = runes?.in_ber_of(&currency_name(unit))?;
        Some(1.0 / in_ber)
    });
    let ber = ber.or_else(|| {
        let price = price?;
        Some(worths.get(&price.rune)? * price.count / price.ber?)
    });
    if let (Some(price), Some(ber), Some(in_ber)) = (price, ber, price.and_then(|p| p.ber)) {
        worths.entry(price.rune.clone()).or_insert(in_ber / price.count * ber);
    }
    let to_bar = 1.0 / ber.unwrap_or(1.0);
    let mut worths: HashMap<String, f64> = (worths.into_iter()).map(|(name, worth)| (name, worth * to_bar)).collect();
    if let (Some(table), Some(_)) = (runes, ber) {
        let names = (table.runes.iter().map(|rune| rune.name.as_str())).chain([crate::rune_list::PERFECT_AMETHYST]);
        for name in names {
            if let Some(in_ber) = table.in_ber_of(name) {
                worths.insert(name.to_string(), in_ber);
            }
        }
    }
    let at_sum = sum.and_then(|sum| {
        let worth = worths.get(&sum.rune)?;
        Some((sum.count * worth, filled_tick(sum, whole.map(RuneTable::ladder).as_ref())))
    });
    let tick = at_sum.or_else(|| {
        let price = price?;
        let worth = worths.get(&price.rune)?;
        let said: String = (rune_parts(price, whole).into_iter())
            .map(|(piece, _)| match piece {
                Piece::Text(text) | Piece::Unit(text) => text,
            })
            .collect();
        Some((price.count * worth, format!("The model's price: {said}")))
    });
    let range = (market.summary.as_ref())
        .and_then(|s| Some((s.q1? * to_bar, s.q3? * to_bar)))
        .filter(|&(lo, hi)| lo > 0.0 && hi > 0.0);
    let sales = (sold.rows.iter())
        .filter(|row| row.sold)
        .filter_map(|row| {
            let worth = row.value? * to_bar;
            let price: String = (row.price.iter())
                .map(|piece| match piece {
                    Piece::Text(text) | Piece::Unit(text) => text.as_str(),
                })
                .collect();
            let rolls = (sold.labels.iter().zip(&row.values))
                .map(|(label, value)| format!("{} {}", label, value.as_deref().unwrap_or("?")))
                .collect::<Vec<_>>()
                .join(", ");
            let lot = row.amount.as_deref().unwrap_or("");
            let hint = if rolls.is_empty() {
                format!("{}: {lot}{price}", row.date)
            } else {
                format!("{}: {lot}{price} · {rolls}", row.date)
            };
            Some((worth, hint))
        })
        .collect();
    let headline = price.and_then(|price| Some((price.rune.clone(), *worths.get(&price.rune)?)));
    let marks = crate::price_bar::Marks {
        tick,
        range,
        range_note: "the middle half of what buyers paid; about one sale in four falls on each side",
        whole: whole.map(RuneTable::ladder),
        sales,
    };
    crate::price_bar::bar_line(marks, &worths, ber.map(|_| 1.0), headline)
}

#[allow(clippy::too_many_arguments)]
fn answer_lines(
    grade: Option<&str>,
    x_typical: f64,
    price: Option<&RunePrice>,
    whole: Option<&RuneTable>,
    scale: Option<&PriceScale>,
    bar: Option<Line>,
    white_base: bool,
    verbose: bool,
) -> (Vec<Line>, Option<String>) {
    let note = (price.is_some_and(RunePrice::last_season)).then(|| "rune price from last season's sales".to_string());
    let base_line = white_base.then(|| {
        let text = "Against other copies of this base; white bases often sell cheap";
        Line::text(text, Ink::Muted).small().kind("base")
    });
    if let (Some(price), Some(scale)) = (price, scale) {
        let mut row = Line {
            hint: Some("The price of this copy in this realm".to_string()),
            ..price_row(rune_parts(price, whole).into_iter())
        };
        let scale = scale_line(scale);
        let scale = if verbose {
            Some(scale)
        } else {
            on_hint(&mut row, &scale);
            None
        };
        return ([Some(row), scale, bar, base_line].into_iter().flatten().collect(), note);
    }
    let mut parts = Vec::new();
    let mut hint = "This copy's price against a typical copy of the item".to_string();
    if let Some(price) = price {
        parts.extend(rune_parts(price, whole));
        parts.push((Piece::Text(" · ".to_string()), false));
        hint = "The price of this copy in this realm, then its price against a typical copy of the item".to_string();
    }
    parts.push((Piece::Text(format!("{:.2}x", x_typical)), true));
    parts.push((Piece::Text(" a typical copy".to_string()), true));
    let mut row = Line {
        hint: Some(hint),
        two: price.is_some(),
        ..price_row(parts.into_iter())
    };
    let grade_line = grade.map(|grade| {
        let (word, third, ink) = match grade {
            "strong" => ("Strong copy", "the top third", Ink::Good),
            "middle" => ("Middle copy", "the middle third", Ink::Text),
            "weak" => ("Weak copy", "the bottom third", Ink::Low),
            _ => ("Copy", "", Ink::Text),
        };
        let rest = if third.is_empty() {
            format!(": {grade}")
        } else {
            format!(": {third} of its copies")
        };
        Line {
            hint: Some("Where this copy ranks among the item's copies".to_string()),
            ..Line::new(vec![Run::new(word).ink(ink), Run::new(rest)]).kind("grade")
        }
    });
    let grade_line = match grade_line {
        Some(line) if !verbose => {
            on_hint(&mut row, &line);
            None
        }
        line => line,
    };
    ([Some(row), bar, grade_line, base_line].into_iter().flatten().collect(), note)
}

fn rune_parts(price: &RunePrice, whole: Option<&RuneTable>) -> Vec<(Piece, bool)> {
    let in_ber = |table: &RuneTable| price.ber.or_else(|| Some(price.count * table.in_ber_of(&price.rune)?));
    let payment = whole.and_then(|table| {
        let ber = in_ber(table)?;
        let ladder = table.ladder();
        Some((ladder.payment(ber)?, ladder.pieces(ber)?, ber))
    });
    if let Some((payment, pieces, ber)) = payment {
        let mut parts: Vec<(Piece, bool)> = pieces.into_iter().map(|p| (p, true)).collect();
        if payment != "1 Ber" {
            parts.push((Piece::Text(format!(" ({} ", amounts::significant(ber))), true));
            parts.push((Piece::Unit("Ber".to_string()), true));
            parts.push((Piece::Text(")".to_string()), true));
        }
        return parts;
    }
    let mut parts = vec![
        (Piece::Text(format!("~{} ", amounts::amount(price.count))), true),
        (Piece::Unit(price.rune.clone()), true),
    ];
    if let Some(ber) = price.ber.filter(|_| price.rune != "Ber") {
        parts.push((Piece::Text(format!(" ({} ", amounts::significant(ber))), true));
        parts.push((Piece::Unit("Ber".to_string()), true));
        parts.push((Piece::Text(")".to_string()), true));
    }
    parts
}

fn lead_in(without: &str, both: bool) -> String {
    if both {
        return format!("Both {}", without);
    }
    let mut chars = without.chars();
    chars.next().map_or(String::new(), |c| c.to_uppercase().collect::<String>() + chars.as_str())
}

fn filled_lines(filled: &FilledPrice, reading: &[filler::Socketable], lead: Option<String>, whole: Option<&Ladder>) -> Vec<Line> {
    let mut rows: Vec<Vec<Piece>> = (filled.fillers.iter().enumerate())
        .map(|(n, filler)| {
            let name = (filler.name.as_deref())
                .or_else(|| reading.get(n).map(|s| s.name.as_str()))
                .unwrap_or("filler");
            match &filler.price {
                Some(price) if filler.floor => after(format!("+ {} from ", name), anchor_pieces(price, whole)),
                Some(price) => after(format!("+ {} ", name), anchor_pieces(price, whole)),
                None => vec![Piece::Text(format!("+ {} not priced", name))],
            }
        })
        .collect();
    if let Some(lead) = lead {
        match rows.first_mut() {
            Some(first) => first.insert(0, Piece::Text(format!("{}: ", lead))),
            None => rows.push(vec![Piece::Text(lead)]),
        }
    }
    rows.extend(filled_sum(filled, whole));
    (rows.into_iter())
        .map(|row| Line::new(row.into_iter().map(Run::piece).collect()))
        .collect()
}

fn filled_sum(filled: &FilledPrice, whole: Option<&Ladder>) -> Option<Vec<Piece>> {
    let sum = filled.sum.as_ref()?;
    Some(after("a filled copy sells for about ".to_string(), anchor_pieces(sum, whole)))
}

pub(crate) fn filled_tick(sum: &ScaleAnchor, whole: Option<&Ladder>) -> String {
    let said: String = (anchor_pieces(sum, whole).into_iter())
        .map(|piece| match piece {
            Piece::Text(text) | Piece::Unit(text) => text,
        })
        .collect();
    format!("A filled copy: about {said}")
}

fn anchor_pieces(anchor: &ScaleAnchor, whole: Option<&Ladder>) -> Vec<Piece> {
    if let Some(pieces) = whole.zip(anchor.ber).and_then(|(ladder, ber)| ladder.pieces(ber)) {
        return pieces;
    }
    vec![
        Piece::Text(format!("~{} ", amounts::amount(anchor.count))),
        Piece::Unit(anchor.rune.clone()),
    ]
}

fn after(text: String, mut pieces: Vec<Piece>) -> Vec<Piece> {
    match pieces.first_mut() {
        Some(Piece::Text(first)) => first.insert_str(0, &text),
        _ => pieces.insert(0, Piece::Text(text)),
    }
    pieces
}

fn scale_line(scale: &PriceScale) -> Line {
    const WHITE: &str = "#ffffff";
    const GOOD: &str = "#00dc00";
    const RUNE: &str = "#ffa807";
    let paint = |mut run: Run, ink: Ink, color: &'static str| {
        run.ink = ink;
        run.color = Some(color.to_string());
        run
    };
    let price = |anchor: &ScaleAnchor| {
        vec![
            paint(Run::new(format!("~{} ", amounts::amount(anchor.count))), Ink::Text, WHITE),
            paint(Run::piece(Piece::Unit(anchor.rune.clone())), Ink::Rune, RUNE),
        ]
    };
    let word = |text: &str, ink: Ink, color: Option<&'static str>| {
        let mut run = Run::new(text);
        run.ink = ink;
        if let Some(color) = color {
            run.color = Some(color.to_string());
        }
        run
    };
    let part = |text: &str, ink: Ink, color: Option<&'static str>, anchor: &ScaleAnchor| {
        let mut runs = vec![word(text, ink, color), paint(Run::new(": "), Ink::Text, WHITE)];
        runs.extend(price(anchor));
        runs
    };
    let dot = || Run::new(" · ").ink(Ink::Muted);
    let (runs, hint) = match scale {
        PriceScale::Spread { ordinary, good, top, .. } => {
            let mut runs = part("Usual roll", Ink::Text, Some(WHITE), ordinary);
            runs.push(dot());
            runs.extend(part("Good roll", Ink::Text, Some(GOOD), good));
            let said = "What copies of this item sell for in this realm: a usual copy (the middle one), a good one (better than three in four)";
            let hint = match top {
                Some(top) => {
                    runs.push(dot());
                    runs.extend(part("Top 10%", Ink::Unique, None, top));
                    format!("{said}, and where the top tenth starts")
                }
                None => format!("{said}\nToo few sellers above this to name a top price"),
            };
            (runs, hint)
        }
        PriceScale::Flat { ordinary, low_ber, high_ber, .. } => {
            let alike = amounts::significant(*low_ber) == amounts::significant(*high_ber);
            let mut runs = vec![paint(
                Run::new(if alike {
                    "All copies sell at "
                } else {
                    "All copies sell near "
                }),
                Ink::Text,
                WHITE,
            )];
            runs.extend(price(ordinary));
            let hint = "Copies of this item sell alike in this realm: from a cheap one (cheaper than three in four) to where the top tenth starts".to_string();
            (runs, hint)
        }
    };
    Line {
        hint: Some(hint),
        ..Line::new(runs).kind("scale")
    }
}

fn declined_words(why: &str) -> &'static str {
    match why {
        "under 30 copies" | "too few copies" => "too few copies of this are priced",
        "no level" => "no level for this in this economy",
        "no sales" => "no sales of this base yet",
        _ => "this copy is not priced",
    }
}

fn trade_price(pieces: Vec<Piece>) -> Vec<Run> {
    let mut price = Vec::new();
    let mut pieces = pieces.into_iter().peekable();
    while let Some(piece) = pieces.next() {
        match (piece, pieces.peek()) {
            (Piece::Text(count), Some(Piece::Unit(name))) if count.trim().parse::<f64>().is_ok() => {
                let text = format!("{}x {}", count.trim(), amounts::unit_label(name));
                price.push(Run::unit(name, text).strong());
                pieces.next();
            }
            (piece, _) => price.push(Run::piece(piece).strong()),
        }
    }
    price
}

fn trade_values(values: &[Option<String>], labels: &[String]) -> Vec<Run> {
    (values.iter().enumerate())
        .map(|(i, value)| match value {
            Some(value) => Run::new(value.clone()).ink(Ink::Stat),
            None => {
                let label = labels.get(i).map_or("this stat", String::as_str);
                Run::new("?").ink(Ink::Muted).hint(format!(
                    "Not typed: the seller left {} out, so it matched whatever it rolled",
                    label
                ))
            }
        })
        .collect()
}

fn trade_up(up: &crate::market_api::TimeUp) -> Run {
    Run {
        dim: up.dim(),
        hint: Some(up.hint.clone()),
        ..Run::new(up.text.clone()).ink(Ink::Muted)
    }
}

fn trade_relist(relists: u32, oldest: Option<&str>) -> Option<String> {
    (relists > 0).then(|| match oldest {
        Some(oldest) => format!("{}× listed, oldest {}", relists + 1, oldest),
        None => format!("{}× listed", relists + 1),
    })
}

const OPEN_TITLE: &str = "Selling now";
const SOLD_TITLE: &str = "Confirmed trades";

fn site_trades(market: &stata_client::Market, blocks: crate::market_api::Blocks, settings: &Settings) -> (Option<TradesView>, Option<TradesView>) {
    let line = |pieces: Vec<Piece>| Line::new(pieces.into_iter().map(Run::piece).collect());
    let view = |title, block: crate::market_api::Block| TradesView {
        title,
        hint: None,
        why: block.why.map(str::to_string),
        header: block.header.filter(|_| settings.verbose || market.nearest),
        note: block.note.filter(|_| settings.verbose).map(str::to_string),
        paid: block.paid.map(line),
        labels: (!block.labels.is_empty()).then(|| block.labels.join(" / ")),
        rows: (block.rows.into_iter())
            .map(|row| TradeLine {
                date: row.date,
                amount: row.amount,
                price: trade_price(row.price),
                values: trade_values(&row.values, &block.labels),
                others: row.others,
                sold: row.sold,
                up: row.up.as_ref().map(trade_up),
                relist: trade_relist(row.relists, row.oldest.as_deref()),
            })
            .collect(),
    };
    let (open, sold) = (settings.show_open, settings.show_sold);
    (
        open.then(|| TradesView {
            hint: blocks.ask_vs_paid.filter(|_| sold).map(hint_text),
            ..view(OPEN_TITLE, blocks.open)
        }),
        sold.then(|| view(SOLD_TITLE, blocks.sold)),
    )
}

fn icon_key(name: &str) -> Option<String> {
    static KNOWN: OnceLock<HashSet<String>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        (std::fs::read_dir(ICONS_DIR).into_iter().flatten().flatten())
            .filter_map(|entry| {
                let path = entry.path();
                let png = path.extension().is_some_and(|e| e == "png");
                png.then(|| path.file_stem()?.to_str().map(str::to_string))
                    .flatten()
            })
            .collect()
    });
    let key = name.to_lowercase().replace(' ', "_");
    known.contains(&key).then_some(key)
}

fn wiki_view(settings: &Settings, local: &Local, s: &State) -> WikiView {
    let topic = wiki::TOPICS
        .get(settings.wiki_topic)
        .copied()
        .unwrap_or(wiki::TOPICS[0]);
    let tabs = (wiki::TOPICS.iter().enumerate())
        .map(|(i, t)| Tab::new(t.tab(), i, i == settings.wiki_topic, true))
        .collect();
    let pages = (topic.pages().iter().enumerate())
        .map(|(i, name)| Tab::new(*name, i, i == settings.wiki_page, true))
        .collect();
    let classes = match topic {
        wiki::Topic::Breakpoints(stat) => (wiki::CLASSES.iter().enumerate())
            .map(|(i, tables)| {
                let known = !tables.tables(stat).is_empty();
                Tab::new(tables.class, i, i == settings.wiki_class, known)
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut picker = None;
    let blocks = match topic {
        wiki::Topic::Breakpoints(stat) => wiki::CLASSES
            .get(settings.wiki_class)
            .map_or_else(Vec::new, |class| breakpoints_page(class, stat)),
        wiki::Topic::Merc => merc_page(),
        wiki::Topic::Cube => match wiki::CubePage::at(settings.wiki_page) {
            wiki::CubePage::General => cube_general_page(),
            wiki::CubePage::Sockets => {
                picker = Some(base_picker(settings, local.picking_base));
                sockets_page(settings.wiki_base, settings.wiki_band)
            }
            wiki::CubePage::Crafting => crafting_page(),
            wiki::CubePage::Sunders => sunders_page(),
        },
        wiki::Topic::Runes => runes_tab(s),
    };
    WikiView {
        title: topic.title(),
        about: topic.about(settings.wiki_page),
        tabs,
        pages,
        classes,
        picker,
        blocks,
    }
}

fn heading(text: impl Into<String>) -> Block {
    Block::Heading { text: text.into() }
}

fn line(line: Line) -> Block {
    Block::Line { line }
}

fn muted(text: impl Into<String>) -> Block {
    line(Line::text(text, Ink::Muted))
}

fn source(text: &str) -> [Block; 2] {
    [
        Block::Space { size: 8.0 },
        line(Line::text(text, Ink::Muted).small()),
    ]
}

fn space(size: f32) -> Block {
    Block::Space { size }
}

fn ingredients_line(ingredients: &str) -> Line {
    let runs = (wiki::ingredient_pieces(ingredients).into_iter())
        .map(|piece| match piece {
            wiki::Ingredient::Between(text) => Run::new(text).ink(Ink::Stat),
            wiki::Ingredient::Item(count, name) => match icon_key(wiki::icon_of(name)) {
                Some(icon) => {
                    let count = count.map(|c| format!("{}x ", c)).unwrap_or_default();
                    Run {
                        icon: Some(icon),
                        hint: Some(name.to_string()),
                        ..Run::new(format!("{}{}", count, amounts::unit_label(name))).ink(Ink::Stat)
                    }
                }
                None => {
                    Run::new(count.map_or(name.to_string(), |c| format!("{} {}", c, name)))
                        .ink(Ink::Stat)
                }
            },
        })
        .collect();
    Line::new(runs)
}

fn recipe(recipe: &wiki::Recipe) -> Block {
    Block::Recipe {
        name: recipe.name.to_string(),
        ingredients: ingredients_line(recipe.ingredients),
        result: (!recipe.result.is_empty()).then(|| recipe.result.to_string()),
    }
}

fn head(columns: &[&str]) -> Vec<Run> {
    columns.iter().map(|c| Run::new(*c).ink(Ink::Muted)).collect()
}

fn breakpoints_page(class: &wiki::ClassTables, stat: wiki::Breakpoint) -> Vec<Block> {
    let tables = class.tables(stat);
    if tables.is_empty() {
        return vec![space(8.0), muted("No mercenary blocks in these tables")];
    }
    let mut columns = head(&["Frames", stat.rate_name()]);
    columns.extend(tables.iter().map(|table| {
        let run = Run::new(table.label(stat)).ink(Ink::Muted);
        if table.form.is_empty() {
            run
        } else {
            run.hint(table.form)
        }
    }));
    let rows = (class.merged(stat).into_iter())
        .map(|row| {
            let mut cells = vec![
                Run::new(row.frames.to_string()),
                Run::new(stat.rate(row.frames)),
            ];
            cells.extend(row.needed.iter().map(|needed| {
                Run::new(needed.map(|n| format!("{}%", n)).unwrap_or_default())
            }));
            cells
        })
        .collect();
    vec![
        space(8.0),
        Block::Table {
            title: Some(class.class.to_string()),
            head: columns,
            rows,
            wide: false,
        },
    ]
}

fn speed_run(wsm: i32) -> Run {
    const FAST: [f32; 3] = [90.0, 220.0, 90.0];
    const MIDDLE: [f32; 3] = [230.0, 200.0, 80.0];
    const SLOW: [f32; 3] = [235.0, 85.0, 75.0];
    let t = (wsm.clamp(-20, 20) as f32 + 20.0) / 40.0;
    let (from, to, t) = if t < 0.5 {
        (FAST, MIDDLE, t * 2.0)
    } else {
        (MIDDLE, SLOW, t * 2.0 - 1.0)
    };
    let [r, g, b] = [0, 1, 2].map(|i| (from[i] + (to[i] - from[i]) * t).round() as u8);
    Run {
        color: Some(format!("#{:02x}{:02x}{:02x}", r, g, b)),
        ..Run::new(format!("{:+}", wsm).replace("+0", "0"))
    }
}

fn merc_page() -> Vec<Block> {
    let mut blocks = vec![space(10.0), heading("Which base")];
    for (name, why) in wiki::MERC_PICKS {
        blocks.push(line(Line::new(vec![
            Run::new(name).strong(),
            Run::new(format!(": {}", why)).ink(Ink::Muted),
        ])));
    }
    let bases = |bases: &[wiki::MercBase]| {
        let rows = (bases.iter())
            .map(|base| {
                let (min, max) = base.eth_damage();
                let (str, dex) = base.eth_requirements();
                vec![
                    Run::new(if base.spear {
                        format!("{} *", base.name)
                    } else {
                        base.name.to_string()
                    }),
                    Run::new(format!("{}-{}", min, max)).ink(Ink::Stat),
                    Run::new(format!("{}", base.eth_average())).ink(Ink::Stat).strong(),
                    speed_run(base.wsm),
                    Run::new(if dex == 0 {
                        format!("{}/-", str)
                    } else {
                        format!("{}/{}", str, dex)
                    }),
                    Run::new(base.eth_merc_level().map_or("-".to_string(), |l| l.to_string())),
                    Run::new(base.max_sockets.to_string()),
                ]
            })
            .collect();
        Block::Table {
            title: None,
            head: head(&["Base", "Dmg", "Avg", "Speed", "Str/Dex", "Lvl", "Max"]),
            rows,
            wide: true,
        }
    };
    blocks.push(space(10.0));
    blocks.push(heading("Elite bases, ethereal"));
    blocks.push(bases(&wiki::ELITE_BASES));
    blocks.push(line(
        Line::text(
            "Dmg, Avg: ethereal two-handed damage and its average · Speed: hidden, lower is \
             faster · Lvl: the merc wears it without +Str · Max: sockets Larzuk gives · \
             * spear, no Insight",
            Ink::Muted,
        )
        .small(),
    ));
    blocks.push(space(10.0));
    blocks.push(heading("Exceptional polearms, ethereal, for an early Insight"));
    blocks.push(bases(&wiki::EXCEPTIONAL_BASES));

    blocks.push(space(10.0));
    blocks.push(heading("Frames per Jab: the IAS each speed needs"));
    let steps: Vec<Vec<(u32, u32)>> = (wiki::WSM_GROUPS.iter())
        .map(|&(w, _)| wiki::ias_breakpoints(w, wiki::jab_frames))
        .collect();
    let slowest = steps.iter().filter_map(|s| s.first()).map(|s| s.1).max();
    let fastest = steps.iter().filter_map(|s| s.last()).map(|s| s.1).min();
    let mut jab_head = vec![Run::new("Frames").ink(Ink::Muted)];
    jab_head.extend(wiki::WSM_GROUPS.iter().map(|&(w, _)| speed_run(w)));
    let mut jab_rows = Vec::new();
    if let (Some(slowest), Some(fastest)) = (slowest, fastest) {
        for frames in (fastest..=slowest).rev() {
            let mut row = vec![Run::new(frames.to_string())];
            for group in &steps {
                row.push(match group.iter().find(|s| s.1 == frames) {
                    Some((ias, _)) => Run::new(format!("{}%", ias)),
                    None => Run::new(""),
                });
            }
            jab_rows.push(row);
        }
    }
    let mut speeds = vec![muted("Bases")];
    for (w, names) in wiki::WSM_GROUPS {
        speeds.push(line(
            Line::new(vec![speed_run(w), Run::new(format!(" {}", names))]).small(),
        ));
        speeds.push(space(2.0));
    }
    blocks.push(Block::Columns {
        columns: vec![
            Column {
                share: 0.0,
                blocks: vec![Block::Table {
                    title: None,
                    head: jab_head,
                    rows: jab_rows,
                    wide: false,
                }],
            },
            Column {
                share: 0.0,
                blocks: speeds,
            },
        ],
    });

    blocks.push(space(10.0));
    blocks.push(heading("Frames per Jab with the usual gear"));
    let mut gear_head = head(&["Gear", "IAS"]);
    gear_head.extend(wiki::WSM_GROUPS.iter().map(|&(w, _)| speed_run(w)));
    let gear_rows = (wiki::GEAR_IAS.iter())
        .map(|&(gear, ias)| {
            let mut row = vec![Run::new(gear), Run::new(format!("{}%", ias))];
            row.extend(
                (wiki::WSM_GROUPS.iter()).map(|&(w, _)| Run::new(wiki::jab_frames(ias, w).to_string())),
            );
            row
        })
        .collect();
    blocks.push(Block::Table {
        title: None,
        head: gear_head,
        rows: gear_rows,
        wide: false,
    });

    blocks.push(space(10.0));
    blocks.push(heading("Good to know"));
    for fact in wiki::MERC_FACTS {
        blocks.push(line(Line::new(vec![
            Run::new("• ").ink(Ink::Gold),
            Run::new(fact),
        ])));
    }
    blocks.push(space(6.0));
    blocks.push(line(
        Line::text("Game data of patch 3.4", Ink::Muted).small(),
    ));
    blocks
}

fn base_picker(settings: &Settings, open: bool) -> Picker {
    let base = settings.wiki_base.min(wiki::SOCKET_BASES.len() - 1);
    let shown = &wiki::SOCKET_BASES[base];
    let bands = (wiki::BANDS.iter().enumerate())
        .map(|(i, name)| Tab::new(*name, i, i == settings.wiki_band, shown.drops_in(i)))
        .collect();
    let columns = if open {
        (wiki::BASE_COLUMNS.iter().enumerate())
            .map(|(column, heading)| {
                let mut kind = None;
                let bases = (wiki::SOCKET_BASES.iter().enumerate())
                    .filter(|(_, b)| b.kind.column() == column)
                    .map(|(i, b)| {
                        let rule = kind.is_some_and(|k| k != b.kind);
                        kind = Some(b.kind);
                        Tab {
                            rule,
                            ..Tab::new(b.name, i, i == base, true)
                        }
                    })
                    .collect();
                BaseColumn { heading, bases }
            })
            .collect()
    } else {
        Vec::new()
    };
    Picker {
        base: shown.name,
        open,
        bands,
        columns,
    }
}

fn sockets_page(base: usize, band: usize) -> Vec<Block> {
    let mut left = vec![
        space(10.0),
        heading("Add sockets"),
        muted("A plain item, normal or ethereal, without sockets; not superior"),
    ];
    left.extend(wiki::SOCKET_RECIPES.iter().map(recipe));
    left.push(space(3.0));
    left.push(muted("Each rolls 1-6, capped at the base's most"));
    left.push(recipe(&wiki::RARE_SOCKET));
    left.push(space(10.0));
    left.push(heading("Remove"));
    left.push(recipe(&wiki::UNSOCKET));
    left.push(space(10.0));
    left.push(heading("Larzuk, once per difficulty"));
    for (quality, sockets) in wiki::LARZUK {
        left.push(line(Line::new(vec![
            Run::new(quality).strong(),
            Run::new(format!(": {}", sockets)).ink(Ink::Muted),
        ])));
    }
    let mut right = vec![space(10.0), heading("Odds"), Block::Picker];
    if let Some(shown) = wiki::SOCKET_BASES.get(base) {
        let most = shown.max_at(band);
        right.push(space(4.0));
        right.push(muted(format!(
            "{} sockets at most at {} (the base: {})",
            most,
            wiki::BANDS[band.min(wiki::BANDS.len() - 1)],
            shown.max
        )));
        right.push(space(2.0));
        right.push(Block::Odds {
            rows: (wiki::socket_odds(most).into_iter())
                .map(|(count, chance)| Odds {
                    label: format!("{} socket{}", count, if count == 1 { "" } else { "s" }),
                    share: chance,
                    percent: format!("{:.0}%", chance * 100.0),
                })
                .collect(),
        });
    }
    let mut blocks = vec![Block::Columns {
        columns: vec![
            Column {
                share: 0.56,
                blocks: left,
            },
            Column {
                share: 0.0,
                blocks: right,
            },
        ],
    }];
    blocks.extend(source("Game data of patch 3.4 (cubemain, itemtypes)"));
    blocks
}

fn crafting_page() -> Vec<Block> {
    let mut blocks = vec![
        space(10.0),
        heading("Recipes"),
        muted("A magic base, a jewel, a rune and a perfect gem; the base's own affixes are lost"),
    ];
    for craft in &wiki::CRAFTS {
        blocks.push(Block::Recipe {
            name: craft.name.to_string(),
            ingredients: ingredients_line(craft.ingredients),
            result: Some(craft.mods.to_string()),
        });
    }
    blocks.push(space(10.0));
    blocks.push(heading("Item level and random affixes"));
    blocks.push(muted(
        "Half your level plus half the base's item level, each rounded down",
    ));
    let rows = wiki::CRAFT_AFFIXES;
    blocks.push(Block::Table {
        title: None,
        head: head(&["Item level", "1 affix", "2", "3", "4"]),
        rows: (rows.iter().enumerate())
            .map(|(i, (from, odds))| {
                let mut row = vec![Run::new(match rows.get(i + 1) {
                    Some((next, _)) => format!("{}-{}", from, next - 1),
                    None => format!("{}+", from),
                })];
                row.extend(odds.iter().map(|chance| {
                    Run::new(if *chance == 0 {
                        "-".to_string()
                    } else {
                        format!("{}%", chance)
                    })
                }));
                row
            })
            .collect(),
        wide: false,
    });
    let four = wiki::CRAFT_AFFIXES[wiki::CRAFT_AFFIXES.len() - 1].0;
    blocks.push(space(10.0));
    blocks.push(heading(format!(
        "Base item level for 4 affixes (item level {}+)",
        four
    )));
    let mut levels = vec![Run::new("Your level").ink(Ink::Muted)];
    levels.extend(wiki::CRAFT_LEVELS.iter().map(|l| Run::new(l.to_string())));
    let mut bases = vec![Run::new("Base ilvl").ink(Ink::Muted)];
    bases.extend(wiki::CRAFT_LEVELS.iter().map(|&level| {
        Run::new(wiki::base_ilvl_for(level, four).map_or("-".to_string(), |b| format!("{}+", b)))
    }));
    blocks.push(Block::Table {
        title: None,
        head: Vec::new(),
        rows: vec![levels, bases],
        wide: false,
    });
    blocks.extend(source("Game data of patch 3.4 (cubemain)"));
    blocks
}

fn cube_general_page() -> Vec<Block> {
    let group = |(title, recipes): &(&str, &[wiki::Recipe])| {
        let mut blocks = vec![heading(*title)];
        blocks.extend(recipes.iter().map(recipe));
        blocks
    };
    let [uniques, rares, rest @ ..] = &wiki::CUBE_RECIPES;
    let mut blocks = vec![
        space(10.0),
        Block::Columns {
            columns: vec![
                Column {
                    share: 0.0,
                    blocks: group(uniques),
                },
                Column {
                    share: 0.0,
                    blocks: group(rares),
                },
            ],
        },
    ];
    for g in rest {
        blocks.push(space(10.0));
        blocks.extend(group(g));
    }
    blocks.push(space(6.0));
    blocks.push(muted(
        "Upgrades keep ethereal, sockets and what is in them; the new level and strength needs apply",
    ));
    blocks.extend(source("Game data of patch 3.4 (cubemain)"));
    blocks
}

fn sunders_page() -> Vec<Block> {
    let mut blocks = vec![
        space(6.0),
        muted("The Latent charms drop in Hell only; the Renewed one comes out at item level 75"),
    ];
    for sunder in &wiki::SUNDER_RECIPES {
        let (harshest, mildest) = sunder.latent;
        blocks.push(space(6.0));
        blocks.push(Block::Recipe {
            name: format!("Renewed {}", sunder.charm),
            ingredients: ingredients_line(&format!(
                "Latent {} + {}",
                sunder.charm, sunder.ingredients
            )),
            result: Some(format!(
                "{} {} to {}% on the Latent, {}% on the Renewed",
                sunder.penalty,
                harshest,
                mildest,
                sunder.renewed()
            )),
        });
        blocks.push(muted(sunder.element));
    }
    blocks.push(space(10.0));
    blocks.push(heading("And one of each line, on every Renewed charm"));
    blocks.extend(wiki::RENEWED_STATS.iter().map(|l| muted(*l)));
    blocks.push(space(6.0));
    blocks.push(muted("No recipe takes a Renewed charm: its rolls are final"));
    blocks.push(muted(
        "A character carries one Renewed charm, of any element, and Latent ones without \
         limit: a second element's charm stays Latent, where its penalty counts",
    ));
    blocks.extend(source("Game data of patch 3.4 (cubemain, uniqueitems, propertygroups)"));
    blocks
}

fn runes_page(
    table: Result<&RuneTable, Line>,
) -> Vec<Block> {
    let mut blocks = vec![space(8.0)];
    let table = match table {
        Ok(table) => table,
        Err(why) => {
            blocks.push(line(why));
            return blocks;
        }
    };
    let count = |n: u32| match n {
        0..1000 => n.to_string(),
        1000..10_000 => format!("{:.1}k", n as f64 / 1000.0),
        _ => format!("{:.0}k", n as f64 / 1000.0),
    };
    let counted = table.runes.iter().any(|rune| rune.trades > 0);
    let columns = ["Rune", "Ist", "Ber", "Trades"];
    let width = if counted { 4 } else { 3 };
    let mut columns = head(&columns[..width]);
    if table.pa_bu.is_some() {
        let pa = crate::rune_list::PERFECT_AMETHYST;
        let icon = icon_key(pa);
        let header = Run {
            text: if icon.is_some() { String::new() } else { "PA".into() },
            icon,
            ..Run::new("").ink(Ink::Muted).hint(pa)
        };
        columns.insert(3.min(columns.len()), header);
    }
    let rows = (table.runes.iter())
        .map(|rune| {
            let (ink, thin) = if rune.is_thin() {
                (Ink::Muted, true)
            } else {
                (Ink::Text, false)
            };
            let mut row = vec![
                Run {
                    icon: icon_key(&rune.name),
                    dim: thin,
                    ..Run::new(rune.name.clone()).ink(ink)
                },
                Run {
                    strong: !thin,
                    ..Run::new(table.in_ist(rune)).ink(ink)
                },
                Run::new(table.in_ber(rune)).ink(ink),
            ];
            if let Some(in_pa) = table.in_pa(rune) {
                let cell = Run::new(if rune.paid_in_pa() { in_pa } else { "–".into() }).ink(Ink::Muted);
                row.push(cell);
            }
            if counted {
                row.push(Run::new(count(rune.trades)).ink(Ink::Muted));
            }
            row
        })
        .collect();
    blocks.push(Block::Table {
        title: None,
        head: columns,
        rows,
        wide: true,
    });
    blocks.push(space(6.0));
    let mut about = format!("{} · as of {}", table.economy, table.date);
    if table.last_season {
        about.push_str(" · last season's sales");
    }
    blocks.extend(source(&about));
    blocks
}

fn runes_tab(s: &State) -> Vec<Block> {
    let table = {
        use crate::rune_list::Runes;
        let muted = |text: &str| Line::text(text, Ink::Muted);
        match s.rune_lists.shown(crate::realm::current(), s.paired) {
            Runes::Table(table) => Ok(table),
            Runes::Empty => Err(muted("No rune prices for this realm")),
            Runes::Asking => Err(muted("Asking stata.gg for rune prices…")),
            failed @ Runes::Failed(why) => Err(Line {
                hint: Some(why.to_string()),
                ..muted(&format!("No rune prices right now: {}", failed.why()))
            }),
            Runes::NotPaired => Err(muted("No rune prices: not paired with stata.gg")),
        }
    };
    runes_page(table)
}

fn rune_table(s: &State) -> Option<&RuneTable> {
    match s.rune_lists.shown(crate::realm::current(), s.paired) {
        crate::rune_list::Runes::Table(table) => Some(table),
        _ => None,
    }
}
