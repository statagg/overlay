use crate::amounts::{self, ABOUT_ONE, Piece};
use crate::panel::view::{BarDot, BarMark, BarRange, BarRune, Line, PriceBar, Run};
use crate::rune_list::Ladder;
use std::collections::HashMap;

const BAR_MARGIN: f64 = 1.6;
const BAR_STACK: f64 = 1.03;
const BAR_COUNTS: [u32; 9] = [1, 2, 3, 5, 10, 20, 30, 50, 100];

const UNIT_RUNES: [&str; 19] = [
    "Hel", "Io", "Lum", "Ko", "Fal", "Lem", "Pul", "Um", "Mal", "Ist", "Gul", "Vex", "Ohm", "Lo",
    "Sur", "Ber", "Jah", "Cham", "Zod",
];
const JUNK_UNIT: &str = "Perfect Amethyst";
const DEAREST_PRICE_RUNE: &str = "Jah";

pub(crate) struct Marks {
    pub tick: Option<(f64, String)>,
    pub range: Option<(f64, f64)>,
    pub range_note: &'static str,
    pub whole: Option<Ladder>,
    pub sales: Vec<(f64, String)>,
}

pub(crate) fn bar_line(
    marks: Marks,
    worths: &HashMap<String, f64>,
    ber: Option<f64>,
    headline: Option<(String, f64)>,
) -> Option<Line> {
    let (tick, range) = (marks.tick, marks.range);
    let dots = stacks(marks.sales);
    let prices: Vec<f64> = tick.iter().map(|(worth, _)| *worth).collect();
    if prices.len() + dots.len() < 2 {
        return None;
    }
    let all = (prices.iter().copied())
        .chain(dots.iter().map(|(worth, _, _)| *worth))
        .chain(range.iter().flat_map(|&(lo, hi)| [lo, hi]));
    let (low, high) = all.fold((f64::MAX, f64::MIN), |(l, h), x| (l.min(x), h.max(x)));
    let (left, right) = (low / BAR_MARGIN, high * BAR_MARGIN);
    let at = |worth: f64| (worth / left).ln() / (right / left).ln();
    let mark = |(worth, hint): (f64, String)| BarMark { at: at(worth), ber: worth, hint };
    let focus = prices.first().copied().unwrap_or((left * right).sqrt());
    let headline = headline
        .filter(|&(_, worth)| worth > 0.0)
        .or_else(|| rune_for(worths, focus));

    let mut said = String::new();
    if let Some((lo, hi)) = range {
        let paid = |worth: f64| marks.whole.as_ref()?.pieces(worth / ber?);
        let end = |worth: f64| match (paid(worth), rune_for(worths, worth)) {
            (Some(pieces), _) => pieces,
            (None, Some((name, rune))) => vec![
                Piece::Text(format!("{} ", amounts::amount(worth / rune))),
                Piece::Unit(name),
            ],
            (None, None) => vec![Piece::Text(format!("{} Ber", amounts::significant(worth)))],
        };
        let mut pieces = vec![Piece::Text("Half of buyers pay between ".to_string())];
        pieces.extend(end(lo));
        pieces.push(Piece::Text(" and ".to_string()));
        pieces.extend(end(hi));
        if let Some(ber) = ber.filter(|_| !worths.is_empty()) {
            pieces.push(Piece::Text(format!(
                " ({}–{} Ber)",
                amounts::significant(lo / ber),
                amounts::significant(hi / ber)
            )));
        }
        said = (pieces.into_iter()).map(|p| Run::piece(p).text).collect();
    }
    let bar = PriceBar {
        left,
        right,
        tick: tick.map(mark),
        range: range.map(|(lo, hi)| BarRange {
            from: at(lo),
            to: at(hi),
            lo,
            hi,
            hint: format!("{}: {}", said, marks.range_note),
        }),
        dots: (dots.into_iter())
            .map(|(worth, count, hint)| BarDot { at: at(worth), ber: worth, count, hint })
            .collect(),
        runes: (bar_runes(worths, headline, left, right).into_iter())
            .map(|(name, worth)| BarRune { at: at(worth), name })
            .collect(),
    };
    Some(Line {
        bar: Some(Box::new(bar)),
        ..Line::new(Vec::new()).small().kind("bar")
    })
}

pub(crate) fn bar_runes(
    worths: &HashMap<String, f64>,
    headline: Option<(String, f64)>,
    left: f64,
    right: f64,
) -> Vec<(String, f64)> {
    let under = headline.as_ref().map_or(f64::INFINITY, |&(_, worth)| worth);
    let runes = runes_between(worths, left, right);
    let mut labels: Vec<(String, f64)> = (runes.into_iter())
        .filter(|&(_, worth)| worth < under)
        .map(|(name, worth)| (amounts::unit_label(name), worth))
        .collect();
    if let Some((name, worth)) = headline {
        let unit = amounts::unit_label(&name);
        labels.extend(
            (BAR_COUNTS.iter())
                .map(|&count| (format!("{} {}", count, unit), worth * f64::from(count)))
                .filter(|(_, worth)| (left..=right).contains(worth)),
        );
    }
    labels
}

fn stacks(mut sales: Vec<(f64, String)>) -> Vec<(f64, usize, String)> {
    sales.retain(|(worth, _)| *worth > 0.0);
    sales.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut stacks: Vec<Vec<(f64, String)>> = Vec::new();
    for sale in sales {
        match stacks.last_mut() {
            Some(stack) if sale.0 <= stack[0].0 * BAR_STACK => stack.push(sale),
            _ => stacks.push(vec![sale]),
        }
    }
    (stacks.into_iter())
        .map(|stack| {
            let mean = (stack.iter().map(|(worth, _)| worth.ln()).sum::<f64>() / stack.len() as f64).exp();
            let hint = (stack.iter()).map(|(_, hint)| hint.as_str()).collect::<Vec<_>>().join("\n");
            (mean, stack.len(), hint)
        })
        .collect()
}

pub(crate) fn rune_for(worths: &HashMap<String, f64>, worth: f64) -> Option<(String, f64)> {
    let of = |name: &str| worths.get(name).copied().filter(|&w| w > 0.0);
    let runes: Vec<(String, f64)> = (UNIT_RUNES.iter().rev())
        .skip_while(|&&r| r != DEAREST_PRICE_RUNE)
        .filter_map(|r| Some((r.to_string(), of(r)?)))
        .collect();
    let cheapest = runes.iter().map(|(_, w)| *w).fold(f64::INFINITY, f64::min);
    let off = |w: f64| (worth / w).ln().abs();
    (runes.into_iter())
        .filter(|_| worth / cheapest >= ABOUT_ONE)
        .min_by(|(_, a), (_, b)| off(*a).total_cmp(&off(*b)).then(b.total_cmp(a)))
        .or_else(|| of(JUNK_UNIT).map(|w| (JUNK_UNIT.to_string(), w)))
}

fn runes_between(worths: &HashMap<String, f64>, lo: f64, hi: f64) -> Vec<(&'static str, f64)> {
    let mut runes: Vec<(&'static str, f64)> = (UNIT_RUNES.iter())
        .filter_map(|&r| Some((r, worths.get(r).copied().filter(|&w| w > 0.0)?)))
        .filter(|&(_, w)| (lo..=hi).contains(&w))
        .collect();
    runes.sort_by(|a, b| a.1.total_cmp(&b.1));
    runes
}
