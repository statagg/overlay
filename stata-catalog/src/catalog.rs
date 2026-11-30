use indexmap::IndexMap;
use serde::Deserialize;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    pub catalog: Version,
    pub templates: Vec<Template>,
    pub dictionaries: IndexMap<String, IndexMap<String, Entry>>,
    pub items: Vec<Item>,
    #[serde(default)]
    pub variants: Vec<VariantRule>,
    pub currencies: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub version: String,
    pub data_build: u32,
    pub format: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub text: String,
    #[serde(rename = "match")]
    pub patterns: Vec<String>,
    pub values: Vec<String>,
    pub params: Vec<String>,
    pub on_items: bool,
    pub per_level: Option<PerLevel>,
    #[serde(default)]
    pub stats: Vec<u32>,
    #[serde(default)]
    pub fixed: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub retired: bool,
}

impl Template {
    pub fn fixed(&self, name: &str) -> Option<&str> {
        self.fixed.get(name)?.as_str()
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PerLevel {
    pub shift: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LadderOnly {
    pub first_season: u32,
    pub last_season: u32,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Entry {
    pub name: Option<String>,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub class: Option<String>,
    pub code: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub base: Option<String>,
    pub set: Option<String>,
    pub sockets: Option<[i64; 2]>,
    pub ladder_only: Option<LadderOnly>,
    #[serde(default)]
    pub types: Vec<String>,
    #[serde(rename = "type")]
    pub item_type: Option<String>,
    pub tier: Option<String>,
    pub class: Option<String>,
    pub level_req: Option<u32>,
    pub str_req: Option<u32>,
    pub dex_req: Option<u32>,
    pub defense: Option<Defense>,
    pub damage: Option<serde_json::Value>,
    pub max_sockets: Option<[u32; 3]>,
    pub ethereal: Option<serde_json::Value>,
    #[serde(default)]
    pub unique_only: bool,
    #[serde(default)]
    pub runes: Vec<String>,
    #[serde(default)]
    pub allowed_bases: Vec<String>,
    pub size: Option<Size>,
    pub group: Option<String>,
    pub code: Option<String>,
    pub stackable: Option<bool>,
    pub lines: Option<Lines>,
    #[serde(default)]
    pub tiers: Vec<Tier>,
    #[serde(default)]
    pub granted: Vec<Granted>,
    #[serde(default)]
    pub slots: BTreeMap<String, Vec<ItemLine>>,
    #[serde(default)]
    pub items: Vec<String>,
    #[serde(default)]
    pub partial: Vec<Tier>,
    #[serde(default)]
    pub full: Vec<ItemLine>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Size {
    pub w: u8,
    pub h: u8,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Defense {
    Range([i64; 2]),
    ByQuality {
        normal: Option<[i64; 2]>,
        ethereal: Option<[i64; 2]>,
    },
}

#[derive(Debug, Clone, Deserialize)]
pub struct VariantRule {
    pub item: Option<String>,
    pub base: Option<String>,
    pub quality: Option<String>,
    pub attribute: String,
    pub from: VariantFrom,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VariantFrom {
    pub templates: Vec<String>,
    #[serde(default)]
    pub map: BTreeMap<String, String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum Lines {
    List(Vec<ItemLine>),
    ByType(BTreeMap<String, Vec<ItemLine>>),
}

#[derive(Debug, Clone, Deserialize)]
pub struct Tier {
    pub pieces: Option<u32>,
    pub with: Option<String>,
    pub lines: Vec<ItemLine>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Granted {
    pub source: String,
    pub qualities: Vec<String>,
    #[serde(default)]
    pub one_of: Vec<Vec<ItemLine>>,
    pub line: Option<ItemLine>,
    pub up_to: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ItemLine {
    Choice {
        #[serde(rename = "oneOf")]
        one_of: Vec<Vec<ItemLine>>,
    },
    Line {
        template: String,
        #[serde(default)]
        fixed: BTreeMap<String, i64>,
        #[serde(default)]
        range: BTreeMap<String, [i64; 2]>,
        #[serde(default)]
        params: BTreeMap<String, ParamKeys>,
    },
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum ParamKeys {
    One(i64),
    Any(Vec<i64>),
}

#[derive(Deserialize)]
struct ForMatching {
    catalog: Version,
    templates: Vec<Template>,
    dictionaries: IndexMap<String, IndexMap<String, Entry>>,
    #[serde(default)]
    currencies: Vec<String>,
}

#[derive(Deserialize)]
struct RawItems {
    #[serde(default)]
    items: Vec<serde_json::Value>,
    #[serde(default)]
    variants: Vec<serde_json::Value>,
}

impl Catalog {
    pub fn from_json(json: &str) -> serde_json::Result<Catalog> {
        serde_json::from_str(json)
    }

    pub fn from_json_lenient(json: &str) -> serde_json::Result<(Catalog, Vec<String>)> {
        let mut catalog = Catalog::from_json_for_matching(json)?;
        let raw: RawItems = serde_json::from_str(json)?;
        let mut skipped = Vec::new();
        for value in raw.items {
            let id = value["id"].as_str().unwrap_or("(no id)").to_string();
            match serde_json::from_value::<Item>(value) {
                Ok(item) => catalog.items.push(item),
                Err(e) => skipped.push(format!("{id}: {e}")),
            }
        }
        for value in raw.variants {
            let of = (value["item"].as_str())
                .or(value["base"].as_str())
                .unwrap_or("(no item)");
            let id = format!("variant rule {of} {}", value["attribute"]);
            match serde_json::from_value::<VariantRule>(value) {
                Ok(rule) => catalog.variants.push(rule),
                Err(e) => skipped.push(format!("{id}: {e}")),
            }
        }
        Ok((catalog, skipped))
    }

    pub fn from_json_for_matching(json: &str) -> serde_json::Result<Catalog> {
        let slim: ForMatching = serde_json::from_str(json)?;
        Ok(Catalog {
            catalog: slim.catalog,
            templates: slim.templates,
            dictionaries: slim.dictionaries,
            items: Vec::new(),
            variants: Vec::new(),
            currencies: slim.currencies,
        })
    }
}
