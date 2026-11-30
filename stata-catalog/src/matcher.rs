use crate::catalog::Catalog;
use crate::text::normalize;
use indexmap::IndexMap;
use regex::{Captures, Regex};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::LazyLock;

const MAX_EDITS: usize = 2;

const BLOCK_LINES: usize = 4;

const DICTIONARIES: [(&str, &str); 2] = [("skill", "skills"), ("monster", "monsters")];

static SLOT_LABEL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^(WEAPONS|ARMOR|HELMS|SHIELDS): ?(.*)$").unwrap());

static SLOT_PARTS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\t\n\x0B\x0C\r ]*,[\t\n\x0B\x0C\r ]*").unwrap());

static NUMBERS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[0-9]+").unwrap());

static PLACEHOLDER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\{([A-Za-z_][A-Za-z0-9_]*)\}").unwrap());

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Ok,
    Corrected,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Slot {
    Weapon,
    Armor,
    Shield,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Param {
    One(String),
    Shared(Vec<String>),
}

impl Param {
    fn from_keys(keys: &[String]) -> Param {
        match keys {
            [key] => Param::One(key.clone()),
            _ => Param::Shared(keys.to_vec()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LineMatch {
    pub indexes: Vec<usize>,
    pub status: Status,
    pub read: String,
    pub template: Option<String>,
    pub values: BTreeMap<String, i64>,
    pub params: BTreeMap<String, Param>,
    pub candidates: Vec<String>,
    pub slot: Option<Slot>,
}

impl LineMatch {
    fn unknown(
        indexes: Vec<usize>,
        read: &str,
        candidates: Vec<String>,
        slot: Option<Slot>,
    ) -> LineMatch {
        LineMatch {
            indexes,
            status: Status::Unknown,
            read: read.to_string(),
            template: None,
            values: BTreeMap::new(),
            params: BTreeMap::new(),
            candidates,
            slot,
        }
    }
}

type Values = BTreeMap<String, i64>;

type Keys = IndexMap<String, Vec<String>>;

type Expansion = (Vec<Segment>, Keys);

#[derive(Debug, Clone)]
enum Hole {
    Value(String),
    Literal(String),
}

#[derive(Debug, Clone)]
struct Skeleton {
    text: String,
    holes: Vec<Hole>,
}

#[derive(Debug)]
struct Single {
    id: String,
    patterns: Vec<Regex>,
    params: Vec<String>,
}

#[derive(Debug)]
struct Block {
    id: String,
    patterns: Vec<Regex>,
    lines: Vec<Skeleton>,
}

#[derive(Debug)]
struct Candidate {
    id: String,
    skeleton: Skeleton,
    params: Keys,
}

#[derive(Debug)]
pub struct Matcher {
    singles: Vec<Single>,
    blocks: Vec<Block>,
    on_items: HashMap<String, bool>,
    names: HashMap<String, Keys>,
    skeletons: HashMap<usize, Vec<Candidate>>,
    skipped: Vec<String>,
}

impl Matcher {
    pub fn new(catalog: &Catalog) -> Result<Matcher, String> {
        let mut names: HashMap<String, Keys> = HashMap::new();
        for (param, dictionary) in DICTIONARIES {
            let mut by_name = Keys::new();
            for (key, entry) in catalog.dictionaries.get(dictionary).into_iter().flatten() {
                for name in entry.name.iter().chain(&entry.aliases) {
                    let keys = by_name.entry(normalize(name)).or_default();
                    if !keys.contains(key) {
                        keys.push(key.clone());
                    }
                }
            }
            names.insert(param.to_string(), by_name);
        }

        let mut singles = Vec::new();
        let mut blocks = Vec::new();
        let mut on_items = HashMap::new();
        let mut skeletons: HashMap<usize, Vec<Candidate>> = HashMap::new();
        let mut skipped = Vec::new();
        for template in &catalog.templates {
            if template.patterns.is_empty() {
                continue;
            }
            let patterns = match template
                .patterns
                .iter()
                .map(|p| Regex::new(p))
                .collect::<Result<Vec<_>, _>>()
            {
                Ok(patterns) => patterns,
                Err(e) => {
                    skipped.push(format!("{}: {e}", template.id));
                    continue;
                }
            };
            let lines: Vec<&str> = template.text.split('\n').collect();

            if patterns.len() > 1 {
                if patterns.len() != BLOCK_LINES || lines.len() != BLOCK_LINES {
                    skipped.push(format!(
                        "{}: a block of {} patterns and {} lines, not {BLOCK_LINES}",
                        template.id,
                        patterns.len(),
                        lines.len()
                    ));
                    continue;
                }
                on_items.insert(template.id.clone(), template.on_items);
                blocks.push(Block {
                    id: template.id.clone(),
                    patterns,
                    lines: lines
                        .iter()
                        .map(|line| skeleton(&[Segment::Text(normalize(line))]))
                        .collect(),
                });
                continue;
            }

            let expanded = match expand(lines[0], &template.values, &template.params, &names) {
                Ok(expanded) => expanded,
                Err(e) => {
                    skipped.push(format!("{}: {e}", template.id));
                    continue;
                }
            };
            on_items.insert(template.id.clone(), template.on_items);
            singles.push(Single {
                id: template.id.clone(),
                patterns,
                params: template.params.clone(),
            });
            for (segments, params) in expanded {
                let skeleton = skeleton(&segments);
                skeletons
                    .entry(skeleton.text.len())
                    .or_default()
                    .push(Candidate {
                        id: template.id.clone(),
                        skeleton,
                        params,
                    });
            }
        }

        if singles.is_empty() && blocks.is_empty() {
            return Err(match skipped.first() {
                Some(first) => format!(
                    "no template could be read ({} skipped; {first})",
                    skipped.len()
                ),
                None => "the catalog has no templates".to_string(),
            });
        }
        Ok(Matcher {
            singles,
            blocks,
            on_items,
            names,
            skeletons,
            skipped,
        })
    }

    pub fn skipped(&self) -> &[String] {
        &self.skipped
    }

    pub fn match_lines<S: AsRef<str>>(&self, raws: &[S]) -> Vec<LineMatch> {
        let texts: Vec<String> = raws.iter().map(|raw| normalize(raw.as_ref())).collect();
        let reads: Vec<(String, Vec<String>)> = texts.iter().map(|t| read(t)).collect();
        let mut matches: BTreeMap<usize, Vec<LineMatch>> = BTreeMap::new();
        let mut covered = HashSet::new();

        let mut i = 0;
        while i + BLOCK_LINES <= texts.len() {
            if let Some(found) = self.match_block(&texts, &reads, i) {
                matches.insert(i, vec![found]);
                covered.extend(i..i + BLOCK_LINES);
                i += BLOCK_LINES;
            } else {
                i += 1;
            }
        }

        let mut continued = None;
        for (i, text) in texts.iter().enumerate() {
            if covered.contains(&i) {
                continued = None;
                continue;
            }

            let mut slot = continued;
            let mut text = text.as_str();
            if let Some((label, rest)) = slot_label(text) {
                slot = Some(match label {
                    "WEAPONS" => Slot::Weapon,
                    "ARMOR" | "HELMS" => Slot::Armor,
                    _ => Slot::Shield,
                });
                text = rest;
            }
            let Some(slot) = slot else {
                matches.insert(i, vec![self.match_text(text, vec![i], None)]);
                continue;
            };

            continued = text.ends_with(',').then_some(slot);
            let mut parts: Vec<&str> = SLOT_PARTS
                .split(text)
                .filter(|part| !part.is_empty())
                .collect();
            if parts.is_empty() {
                parts.push("");
            }
            matches.insert(
                i,
                parts
                    .into_iter()
                    .map(|part| self.match_text(part, vec![i], Some(slot)))
                    .collect(),
            );
        }

        matches.into_values().flatten().collect()
    }

    fn match_text(&self, text: &str, indexes: Vec<usize>, slot: Option<Slot>) -> LineMatch {
        let mut hits: IndexMap<&str, (Values, BTreeMap<String, Param>)> = IndexMap::new();
        for template in &self.singles {
            for pattern in &template.patterns {
                let Some(groups) = pattern.captures(text) else {
                    continue;
                };
                if let Some(params) = self.resolve(&template.params, pattern, &groups) {
                    hits.insert(
                        &template.id,
                        (
                            values(&template.id, &template.params, pattern, &groups),
                            params,
                        ),
                    );
                    break;
                }
            }
        }

        if hits.is_empty() {
            return self.correct(text, indexes, slot);
        }
        let candidates: Vec<String> = hits.keys().map(|id| id.to_string()).collect();
        let Some(chosen) = self.tie_break(&candidates) else {
            return LineMatch::unknown(indexes, text, candidates, slot);
        };
        let (values, params) = hits.swap_remove(chosen.as_str()).unwrap();
        LineMatch {
            indexes,
            status: Status::Ok,
            read: text.to_string(),
            template: Some(chosen),
            values,
            params,
            candidates,
            slot,
        }
    }

    fn correct(&self, text: &str, indexes: Vec<usize>, slot: Option<Slot>) -> LineMatch {
        if text.is_empty() {
            return LineMatch::unknown(indexes, text, vec![], slot);
        }

        let (read, numbers) = read(text);
        let length = read.len();
        let mut best = MAX_EDITS;
        let mut nearest: Vec<(&Candidate, Values)> = Vec::new();
        for l in length.saturating_sub(MAX_EDITS)..=length + MAX_EDITS {
            for candidate in self.skeletons.get(&l).into_iter().flatten() {
                let distance = levenshtein(read.as_bytes(), candidate.skeleton.text.as_bytes());
                if distance > best {
                    continue;
                }
                let Some(values) = fill(&candidate.skeleton.holes, &numbers) else {
                    continue;
                };
                if distance < best {
                    best = distance;
                    nearest.clear();
                }
                nearest.push((candidate, values));
            }
        }

        let texts: HashSet<&str> = nearest
            .iter()
            .map(|(c, _)| c.skeleton.text.as_str())
            .collect();
        let mut candidates: Vec<String> = Vec::new();
        for (candidate, _) in &nearest {
            if !candidates.contains(&candidate.id) {
                candidates.push(candidate.id.clone());
            }
        }
        if nearest.is_empty() || texts.len() > 1 {
            return LineMatch::unknown(indexes, text, candidates, slot);
        }
        let Some(chosen) = self.tie_break(&candidates) else {
            return LineMatch::unknown(indexes, text, candidates, slot);
        };
        let (candidate, values) = nearest.into_iter().find(|(c, _)| c.id == chosen).unwrap();
        LineMatch {
            indexes,
            status: Status::Corrected,
            read: text.to_string(),
            values: signed(&chosen, values),
            params: candidate
                .params
                .iter()
                .map(|(name, keys)| (name.clone(), Param::from_keys(keys)))
                .collect(),
            template: Some(chosen),
            candidates,
            slot,
        }
    }

    fn match_block(
        &self,
        texts: &[String],
        reads: &[(String, Vec<String>)],
        first: usize,
    ) -> Option<LineMatch> {
        let indexes: Vec<usize> = (first..first + BLOCK_LINES).collect();
        let read = texts[first..first + BLOCK_LINES].join("\n");

        let exact: Vec<String> = self
            .blocks
            .iter()
            .filter(|block| {
                block.patterns.iter().enumerate().all(|(k, pattern)| {
                    texts
                        .get(first + k)
                        .is_some_and(|text| pattern.is_match(text))
                })
            })
            .map(|block| block.id.clone())
            .collect();
        if !exact.is_empty() {
            return Some(match self.tie_break(&exact) {
                None => LineMatch::unknown(indexes, &read, exact, None),
                Some(chosen) => LineMatch {
                    indexes,
                    status: Status::Ok,
                    read,
                    template: Some(chosen),
                    values: BTreeMap::new(),
                    params: BTreeMap::new(),
                    candidates: exact,
                    slot: None,
                },
            });
        }

        let mut best = MAX_EDITS;
        let mut nearest: IndexMap<String, Vec<String>> = IndexMap::new();
        'blocks: for block in &self.blocks {
            let mut distance = 0;
            for (k, skeleton) in block.lines.iter().enumerate() {
                let Some((line, numbers)) = reads.get(first + k) else {
                    continue 'blocks;
                };
                if line.len().abs_diff(skeleton.text.len()) > best - distance
                    || fill(&skeleton.holes, numbers).is_none()
                {
                    continue 'blocks;
                }
                distance += levenshtein(line.as_bytes(), skeleton.text.as_bytes());
                if distance > best {
                    continue 'blocks;
                }
            }
            if distance < best {
                best = distance;
                nearest.clear();
            }
            let text = block
                .lines
                .iter()
                .map(|s| s.text.as_str())
                .collect::<Vec<_>>()
                .join("\n");
            nearest.entry(text).or_default().push(block.id.clone());
        }

        if nearest.len() != 1 {
            return None;
        }
        let candidates = nearest.into_values().next().unwrap();
        let chosen = self.tie_break(&candidates)?;
        Some(LineMatch {
            indexes,
            status: Status::Corrected,
            read,
            template: Some(chosen),
            values: BTreeMap::new(),
            params: BTreeMap::new(),
            candidates,
            slot: None,
        })
    }

    fn tie_break(&self, ids: &[String]) -> Option<String> {
        if let [id] = ids {
            return Some(id.clone());
        }
        let on_items: Vec<&String> = ids
            .iter()
            .filter(|id| self.on_items.get(*id) == Some(&true))
            .collect();
        match on_items[..] {
            [id] => Some(id.clone()),
            _ => None,
        }
    }

    fn resolve(
        &self,
        params: &[String],
        pattern: &Regex,
        groups: &Captures,
    ) -> Option<BTreeMap<String, Param>> {
        let mut resolved = BTreeMap::new();
        for param in params {
            let Some(name) = group(pattern, groups, param) else {
                continue;
            };
            let keys = self.names.get(param)?.get(name)?;
            resolved.insert(param.clone(), Param::from_keys(keys));
        }
        Some(resolved)
    }
}

pub fn slot_label(normalized: &str) -> Option<(&str, &str)> {
    let label = SLOT_LABEL.captures(normalized)?;
    Some((
        label.get(1)?.as_str(),
        label.get(2).map_or("", |m| m.as_str()),
    ))
}

fn group<'t>(pattern: &Regex, groups: &Captures<'t>, name: &str) -> Option<&'t str> {
    let index = pattern.capture_names().position(|n| n == Some(name))?;
    if let Some(m) = groups.get(index) {
        return Some(m.as_str());
    }
    (index + 1..groups.len())
        .any(|later| groups.get(later).is_some())
        .then_some("")
}

fn values(
    id: &str,
    params: &[String],
    pattern: &Regex,
    groups: &Captures,
) -> BTreeMap<String, i64> {
    let mut values = BTreeMap::new();
    for name in pattern.capture_names().flatten() {
        if params.iter().any(|p| p == name) {
            continue;
        }
        if let Some(digits) = groups
            .name(name)
            .map(|m| m.as_str())
            .filter(|d| !d.is_empty())
        {
            values.insert(name.to_string(), number(digits));
        }
    }
    signed(id, values)
}

fn number(digits: &str) -> i64 {
    digits.parse().unwrap_or(i64::MAX)
}

fn signed(id: &str, mut values: Values) -> Values {
    if id.ends_with(":neg")
        && let Some(v) = values.get_mut("v")
    {
        *v = -*v;
    }
    values
}

fn read(text: &str) -> (String, Vec<String>) {
    let numbers = NUMBERS
        .find_iter(text)
        .map(|m| m.as_str().to_string())
        .collect();
    (NUMBERS.replace_all(text, "#").into_owned(), numbers)
}

fn fill(holes: &[Hole], numbers: &[String]) -> Option<Values> {
    if holes.len() != numbers.len() {
        return None;
    }
    let mut values = BTreeMap::new();
    for (hole, digits) in holes.iter().zip(numbers) {
        match hole {
            Hole::Literal(printed) if printed != digits => return None,
            Hole::Literal(_) => {}
            Hole::Value(name) => {
                values.insert(name.clone(), number(digits));
            }
        }
    }
    Some(values)
}

#[derive(Clone)]
enum Segment {
    Text(String),
    Value(String),
}

fn expand(
    line: &str,
    values: &[String],
    params: &[String],
    names: &HashMap<String, Keys>,
) -> Result<Vec<Expansion>, String> {
    let mut placeholders = Vec::new();
    let marked = PLACEHOLDER.replace_all(line, |c: &Captures| {
        placeholders.push(c[1].to_string());
        format!("\0{}\0", placeholders.len() - 1)
    });
    let normalized = normalize(&marked);

    let mut expanded: Vec<Expansion> = vec![(vec![], IndexMap::new())];
    for (k, part) in normalized.split('\0').enumerate() {
        if k % 2 == 0 {
            for (segments, _) in &mut expanded {
                segments.push(Segment::Text(part.to_string()));
            }
            continue;
        }
        let name = &placeholders[part.parse::<usize>().map_err(|e| e.to_string())?];
        if values.contains(name) {
            for (segments, _) in &mut expanded {
                segments.push(Segment::Value(name.clone()));
            }
        } else if params.contains(name) {
            let mut next = Vec::new();
            for (segments, resolved) in &expanded {
                for (text, keys) in names.get(name).into_iter().flatten() {
                    let mut segments = segments.clone();
                    segments.push(Segment::Text(text.clone()));
                    let mut resolved = resolved.clone();
                    resolved.insert(name.clone(), keys.clone());
                    next.push((segments, resolved));
                }
            }
            expanded = next;
        } else {
            return Err(format!(
                "Placeholder {{{name}}} is not in values or params: {line}"
            ));
        }
    }
    Ok(expanded)
}

fn skeleton(segments: &[Segment]) -> Skeleton {
    let mut text = String::new();
    let mut holes = Vec::new();
    for segment in segments {
        match segment {
            Segment::Value(name) => {
                text.push('#');
                holes.push(Hole::Value(name.clone()));
            }
            Segment::Text(content) => {
                let mut last = 0;
                for m in NUMBERS.find_iter(content) {
                    text.push_str(&content[last..m.start()]);
                    text.push('#');
                    holes.push(Hole::Literal(m.as_str().to_string()));
                    last = m.end();
                }
                text.push_str(&content[last..]);
            }
        }
    }
    Skeleton { text, holes }
}

fn levenshtein(a: &[u8], b: &[u8]) -> usize {
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, &ca) in a.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(diagonal + usize::from(ca != cb));
            diagonal = above;
        }
    }
    row[b.len()]
}
