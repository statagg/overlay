use serde::Deserialize;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

const NAME_CHARS_PER_EDIT: usize = 4;
const MAX_NAME_EDITS: usize = 4;
const LINE_CHARS_PER_EDIT: usize = 8;
const MAX_LINE_EDITS: usize = 3;
const SLOT_PREFIXES: [&str; 4] = ["WEAPONS: ", "ARMOR: ", "HELMS: ", "SHIELDS: "];

#[derive(Deserialize)]
struct Lexicon {
    names: Vec<String>,
    lines: Vec<String>,
    bases: Vec<Base>,
    rare_prefixes: Vec<String>,
    rare_suffixes: Vec<String>,
}

#[derive(Debug, Deserialize)]
pub struct Base {
    pub name: String,
    pub defense: Option<(u32, u32)>,
    pub sockets: u32,
}

fn lexicon() -> &'static Lexicon {
    static LEXICON: OnceLock<Lexicon> = OnceLock::new();
    LEXICON.get_or_init(|| {
        serde_json::from_str(include_str!("../../data/lexicon.json"))
            .expect("data/lexicon.json is valid")
    })
}

struct Entry {
    text: Vec<u8>,
    display: String,
    numbers: usize,
    signs: Vec<Option<u8>>,
    is_name: bool,
}

fn entries() -> &'static [Entry] {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    ENTRIES.get_or_init(|| {
        let entry = |display: &String, is_name| Entry {
            numbers: display.matches('#').count(),
            signs: signs(display.as_bytes()),
            text: display.to_uppercase().into_bytes(),
            display: display.clone(),
            is_name,
        };
        let lexicon = lexicon();
        lexicon
            .names
            .iter()
            .map(|n| entry(n, true))
            .chain(lexicon.lines.iter().map(|l| entry(l, false)))
            .collect()
    })
}

pub fn base_in(name: &str) -> Option<&'static Base> {
    let padded = format!(" {} ", name);
    lexicon()
        .bases
        .iter()
        .filter(|base| padded.contains(&format!(" {} ", base.name.to_uppercase())))
        .max_by_key(|base| base.name.len())
}

fn exact(pattern: &[u8]) -> Option<&'static Entry> {
    static BY_TEXT: OnceLock<HashMap<&'static [u8], &'static Entry>> = OnceLock::new();
    BY_TEXT
        .get_or_init(|| entries().iter().map(|e| (&e.text[..], e)).collect())
        .get(pattern)
        .copied()
}

pub fn is_name(line: &str) -> bool {
    exact(line.as_bytes()).is_some_and(|e| e.is_name)
}

fn is_rare_name(line: &str) -> bool {
    let (prefixes, suffixes) = rare_words();
    line.split_once(' ')
        .is_some_and(|(prefix, suffix)| prefixes.contains(prefix) && suffixes.contains(suffix))
}

fn rare_words() -> &'static (HashSet<String>, HashSet<String>) {
    static WORDS: OnceLock<(HashSet<String>, HashSet<String>)> = OnceLock::new();
    WORDS.get_or_init(|| {
        let upper = |words: &[String]| words.iter().map(|w| w.to_uppercase()).collect();
        (upper(&lexicon().rare_prefixes), upper(&lexicon().rare_suffixes))
    })
}

fn near_rare_name(line: &str) -> Option<String> {
    let (prefixes, suffixes) = rare_words();
    let (prefix, suffix) = line.split_once(' ')?;
    if suffix.contains(' ') {
        return None;
    }
    let only_near = |word: &str, words: &HashSet<String>| {
        let mut near = words
            .iter()
            .filter(|w| bounded_distance(word.as_bytes(), w.as_bytes(), 1).is_some());
        match (near.next(), near.next()) {
            (Some(one), None) => Some(one.clone()),
            _ => None,
        }
    };
    if prefixes.contains(prefix) {
        only_near(suffix, suffixes).map(|suffix| format!("{} {}", prefix, suffix))
    } else if suffixes.contains(suffix) {
        only_near(prefix, prefixes).map(|prefix| format!("{} {}", prefix, suffix))
    } else {
        None
    }
}

pub fn display(line: &str) -> Option<String> {
    for prefix in SLOT_PREFIXES {
        if let Some(rest) = line.strip_prefix(prefix) {
            let slot = prefix[..1].to_string() + &prefix[1..].to_lowercase();
            return display(rest).map(|rest| slot + &rest);
        }
    }
    let (pattern, numbers) = split_numbers(line);
    exact(&pattern).map(|e| fill(e.display.as_bytes(), &numbers))
}

pub fn snap(line: &str) -> String {
    for prefix in SLOT_PREFIXES {
        if let Some(rest) = line.strip_prefix(prefix) {
            return format!("{}{}", prefix, snap(rest));
        }
    }
    if is_rare_name(line) {
        return line.to_string();
    }
    let (pattern, numbers) = split_numbers(line);
    let read_signs = signs(&pattern);
    let allowed = |entry: &Entry| {
        let (per_edit, max) = if entry.is_name {
            (NAME_CHARS_PER_EDIT, MAX_NAME_EDITS)
        } else {
            (LINE_CHARS_PER_EDIT, MAX_LINE_EDITS)
        };
        (entry.text.len() / per_edit).min(max)
    };

    let mut best: Option<(usize, &Entry)> = None;
    let mut runner_up = usize::MAX;
    for entry in entries().iter().filter(|e| e.numbers == numbers.len()) {
        let limit = allowed(entry) + 1;
        let Some(distance) = bounded_distance(&pattern, &entry.text, limit) else {
            continue;
        };
        let changes_a_sign = (read_signs.iter().zip(&entry.signs))
            .any(|(read, entry)| read.is_some() && read != entry);
        if changes_a_sign {
            continue;
        }
        match best {
            Some((d, _)) if distance >= d => runner_up = runner_up.min(distance),
            _ => {
                if let Some((d, _)) = best {
                    runner_up = runner_up.min(d);
                }
                best = Some((distance, entry));
            }
        }
    }
    match best {
        Some((distance, entry))
            if distance <= allowed(entry) && (distance == 0 || runner_up > distance + 1) =>
        {
            fill(&entry.text, &numbers)
        }
        _ => near_rare_name(line).unwrap_or_else(|| line.to_string()),
    }
}

fn split_numbers(line: &str) -> (Vec<u8>, Vec<&str>) {
    let mut pattern = Vec::with_capacity(line.len());
    let mut numbers = Vec::new();
    let mut start = None;
    for (i, c) in line
        .char_indices()
        .chain(std::iter::once((line.len(), ' ')))
    {
        match (c.is_ascii_digit(), start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                numbers.push(&line[s..i]);
                pattern.push(b'#');
                start = None;
            }
            _ => {}
        }
        if !c.is_ascii_digit() && i < line.len() {
            let mut buf = [0u8; 4];
            pattern.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
        }
    }
    (pattern, numbers)
}

fn signs(pattern: &[u8]) -> Vec<Option<u8>> {
    let mut out = Vec::new();
    for i in (0..pattern.len()).filter(|&i| pattern[i] == b'#') {
        let start = pattern[..i]
            .iter()
            .rposition(|&c| c != b'+' && c != b'-')
            .map_or(0, |p| p + 1);
        let run = &pattern[start..i];
        let after_number = start > 0 && pattern[start - 1] == b'#';
        out.push(match run.first() {
            Some(&sign) if !after_number && run.iter().all(|&c| c == sign) => Some(sign),
            _ => None,
        });
    }
    out
}

fn fill(template: &[u8], numbers: &[&str]) -> String {
    let mut numbers = numbers.iter();
    let mut out = String::with_capacity(template.len() + 8);
    for &c in template {
        if c == b'#' {
            out.push_str(numbers.next().copied().unwrap_or("#"));
        } else {
            out.push(c as char);
        }
    }
    out
}

fn bounded_distance(a: &[u8], b: &[u8], limit: usize) -> Option<usize> {
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    const FAR: usize = usize::MAX / 2;
    let mut previous = vec![FAR; b.len() + 1];
    let mut current = vec![FAR; b.len() + 1];
    for (j, cell) in previous.iter_mut().enumerate().take(limit.min(b.len()) + 1) {
        *cell = j;
    }
    for i in 1..=a.len() {
        let from = i.saturating_sub(limit).max(1);
        let to = (i + limit).min(b.len());
        current.fill(FAR);
        if i <= limit {
            current[0] = i;
        }
        let mut row_min = current[0];
        for j in from..=to {
            let substitution = previous[j - 1] + usize::from(a[i - 1] != b[j - 1]);
            current[j] = substitution.min(previous[j] + 1).min(current[j - 1] + 1);
            row_min = row_min.min(current[j]);
        }
        if row_min > limit {
            return None;
        }
        std::mem::swap(&mut previous, &mut current);
    }
    Some(previous[b.len()]).filter(|&d| d <= limit)
}
