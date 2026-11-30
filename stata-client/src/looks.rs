use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::Config;

#[derive(Debug, Clone, PartialEq)]
pub struct Art {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BaseLooks {
    pub w: u32,
    pub h: u32,
    pub hd: Vec<Art>,
    pub classic: Vec<Art>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Looks {
    pub version: String,
    pub bases: HashMap<String, BaseLooks>,
    pub items: HashMap<String, BaseLooks>,
}

impl Looks {
    pub const MAX_CELLS: u32 = 4;
    pub const MAX_PX: u32 = 512;
    pub const MAX_PICTURES: usize = 1024;
    pub const MAX_SET: usize = 128;
    pub const MAX_PICTURE_BYTES: usize = 512 * 1024;
    pub const MAX_TOTAL_BYTES: usize = 64 * 1024 * 1024;
    pub const MAX_DECODED_BYTES: usize = 64 * 1024 * 1024;
}

#[derive(Deserialize)]
struct LooksJson {
    version: String,
    bases: HashMap<String, BaseJson>,
    #[serde(default)]
    items: HashMap<String, BaseJson>,
}

impl LooksJson {
    fn entries(&self) -> impl Iterator<Item = (&String, &BaseJson)> {
        self.bases.iter().chain(&self.items)
    }

    fn urls(&self) -> impl Iterator<Item = &String> {
        self.entries()
            .flat_map(|(_, base)| base.hd.iter().chain(&base.classic))
    }
}

#[derive(Deserialize)]
struct BaseJson {
    w: u32,
    h: u32,
    hd: Vec<String>,
    classic: Vec<String>,
}

pub(crate) async fn fetch(
    http: &reqwest::Client,
    config: &Config,
    dir: &Path,
) -> Result<Looks, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (json_path, etag_path) = (dir.join("looks.json"), dir.join("etag"));
    let cached = read_capped(&json_path, crate::client::MAX_RESPONSE_BYTES as u64);
    let mut request = http
        .get(format!("{}/api/v1/looks", config.url))
        .bearer_auth(&config.token)
        .header("Accept", "application/json");
    if let (Some(_), Some(etag)) = (
        &cached,
        read_capped(&etag_path, 1024).and_then(|bytes| String::from_utf8(bytes).ok()),
    ) {
        let etag = etag.trim();
        if !etag.is_empty() {
            request = request.header("If-None-Match", etag);
        }
    }
    let mut fresh = false;
    let mut fresh_etag: Option<String> = None;
    let body = match request.send().await {
        Ok(response)
            if response.status() == reqwest::StatusCode::NOT_MODIFIED && cached.is_some() =>
        {
            cached.unwrap()
        }
        Ok(response) if response.status().is_success() => {
            fresh_etag = (response.headers().get("etag"))
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            fresh = true;
            crate::client::read_body(response)
                .await
                .map_err(|e| e.into_message(|err| err.to_string()))?
        }
        Ok(response) => match cached {
            Some(cached) => cached,
            None => return Err(format!("the site answered {}", response.status())),
        },
        Err(e) => match cached {
            Some(cached) => cached,
            None => return Err(e.to_string()),
        },
    };
    let json: LooksJson = serde_json::from_slice(&body).map_err(|e| format!("looks JSON: {e}"))?;
    within_caps(&json)?;

    let folder = dir.join(file_name(&json.version)?);
    let mut places = HashMap::new();
    for url in json.urls() {
        places.insert(url.as_str(), place(config, &folder, url)?);
    }
    let created = !folder.exists();
    std::fs::create_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let mut pending = Vec::new();
    let mut encoded = 0usize;
    let mut decoded = 0usize;
    let mut pictures = HashMap::new();
    for url in json.urls() {
        let (path, picture) = &places[url.as_str()];
        if pictures.contains_key(path) {
            continue;
        }
        match art(http, config, path, picture, &mut encoded, &mut decoded).await {
            Ok((picture, write)) => {
                if let Some(write) = write {
                    pending.push(write);
                }
                pictures.insert(path.clone(), picture);
            }
            Err(e) => {
                drop_empty_version(created, &folder);
                return Err(e);
            }
        }
    }
    let (bases, items) = match assemble(&json, &folder, pictures, &mut decoded) {
        Ok(entries) => entries,
        Err(e) => {
            drop_empty_version(created, &folder);
            return Err(e);
        }
    };
    let mut wrote = Vec::new();
    for (path, bytes) in &pending {
        if let Err(e) = std::fs::write(path, bytes) {
            let _ = std::fs::remove_file(path);
            for path in &wrote {
                let _ = std::fs::remove_file(path);
            }
            drop_empty_version(created, &folder);
            return Err(format!("{}: {e}", path.display()));
        }
        wrote.push(path.clone());
    }
    if fresh {
        match std::fs::write(&json_path, &body) {
            Ok(()) => {
                match &fresh_etag {
                    Some(etag) => drop(std::fs::write(&etag_path, etag)),
                    None => drop(std::fs::remove_file(&etag_path)),
                }
                let listed = places.values().map(|(path, _)| path.as_path());
                for pruned in [
                    drop_other_versions(dir, &json.version),
                    drop_unlisted(&folder, listed),
                ] {
                    if let Err(e) = pruned {
                        eprintln!("[Stata] Old look pictures not removed: {e}");
                    }
                }
            }
            Err(e) => eprintln!("[Stata] Looks not cached: {e}"),
        }
    }
    Ok(Looks {
        version: json.version,
        bases,
        items,
    })
}

type Entries = HashMap<String, BaseLooks>;

fn assemble(
    json: &LooksJson,
    folder: &Path,
    mut pictures: HashMap<PathBuf, Art>,
    decoded: &mut usize,
) -> Result<(Entries, Entries), String> {
    let mut left: HashMap<PathBuf, usize> = HashMap::new();
    for url in json.urls() {
        *left.entry(folder.join(art_file(url)?)).or_default() += 1;
    }
    let mut take = |url: &String| -> Result<Art, String> {
        let path = folder.join(art_file(url)?);
        let missing = || format!("{}: not read", path.display());
        let uses = left.get_mut(&path).ok_or_else(missing)?;
        *uses -= 1;
        if *uses == 0 {
            return pictures.remove(&path).ok_or_else(missing);
        }
        let art = pictures.get(&path).ok_or_else(missing)?;
        admit_decoded(decoded, art.rgba.len())?;
        Ok(art.clone())
    };
    let mut entries = |listed: &HashMap<String, BaseJson>| -> Result<Entries, String> {
        let mut kept = HashMap::new();
        for (key, entry) in listed {
            let hd = entry.hd.iter().map(&mut take).collect::<Result<_, _>>()?;
            let classic = entry.classic.iter().map(&mut take).collect::<Result<_, _>>()?;
            let looks = BaseLooks {
                w: entry.w,
                h: entry.h,
                hd,
                classic,
            };
            kept.insert(key.clone(), looks);
        }
        Ok(kept)
    };
    let bases = entries(&json.bases)?;
    let items = entries(&json.items)?;
    Ok((bases, items))
}

fn art_file(url: &str) -> Result<String, String> {
    file_name(url.split("/images/").last().unwrap_or(url))
}

fn place(config: &Config, folder: &Path, url: &str) -> Result<(PathBuf, reqwest::Url), String> {
    let path = folder.join(art_file(url)?);
    if let Ok(meta) = std::fs::metadata(&path) {
        if !meta.is_file() {
            return Err(format!("{}: not a file", path.display()));
        }
        if meta.len() > Looks::MAX_PICTURE_BYTES as u64 {
            return Err(format!(
                "{}: a look picture is at most {} bytes",
                path.display(),
                Looks::MAX_PICTURE_BYTES
            ));
        }
    }
    Ok((path, picture_on_site(&config.url, url)?))
}

async fn art(
    http: &reqwest::Client,
    config: &Config,
    path: &Path,
    picture: &reqwest::Url,
    encoded: &mut usize,
    decoded: &mut usize,
) -> Result<(Art, Option<(PathBuf, Vec<u8>)>), String> {
    let (encoded_before, decoded_before) = (*encoded, *decoded);
    if let Some(bytes) = read_capped(path, Looks::MAX_PICTURE_BYTES as u64) {
        match take_picture(&bytes, encoded, decoded) {
            Ok(art) => return Ok((art, None)),
            Err(e) if e == "not a WebP picture" => {
                *encoded = encoded_before;
                *decoded = decoded_before;
                let _ = std::fs::remove_file(path);
            }
            Err(e) => {
                *encoded = encoded_before;
                *decoded = decoded_before;
                return Err(format!("{}: {e}", path.display()));
            }
        }
    }
    let response = http
        .get(picture.clone())
        .bearer_auth(&config.token)
        .send()
        .await
        .map_err(|e| format!("{picture}: {e}"))?;
    if !response.status().is_success() {
        return Err(format!("{picture}: {}", response.status()));
    }
    let bytes = crate::client::read_body(response)
        .await
        .map_err(|e| e.into_message(|err| err.to_string()))?;
    let art = take_picture(&bytes, encoded, decoded).map_err(|e| format!("{picture}: {e}"))?;
    Ok((art, Some((path.to_path_buf(), bytes))))
}

fn take_picture(bytes: &[u8], encoded: &mut usize, decoded: &mut usize) -> Result<Art, String> {
    admit_encoded(encoded, bytes.len())?;
    let art = decode(bytes, *decoded)?;
    *decoded += art.rgba.len();
    Ok(art)
}

fn admit_encoded(total: &mut usize, len: usize) -> Result<(), String> {
    if len > Looks::MAX_PICTURE_BYTES {
        return Err(format!(
            "a look picture is at most {} bytes",
            Looks::MAX_PICTURE_BYTES
        ));
    }
    let next = total.saturating_add(len);
    if next > Looks::MAX_TOTAL_BYTES {
        return Err(format!(
            "the looks answer holds at most {} picture bytes",
            Looks::MAX_TOTAL_BYTES
        ));
    }
    *total = next;
    Ok(())
}

fn admit_decoded(total: &mut usize, len: usize) -> Result<(), String> {
    let next = total.saturating_add(len);
    if next > Looks::MAX_DECODED_BYTES {
        return Err(format!(
            "the looks hold at most {} decoded bytes",
            Looks::MAX_DECODED_BYTES
        ));
    }
    *total = next;
    Ok(())
}

fn picture_on_site(site: &str, url: &str) -> Result<reqwest::Url, String> {
    let base = reqwest::Url::parse(site).map_err(|e| format!("STATA_URL: {e}"))?;
    let resolved = base.join(url).map_err(|e| format!("{url}: {e}"))?;
    if !same_site(&base, &resolved) {
        return Err(format!("{url}: not on the site"));
    }
    Ok(resolved)
}

fn same_site(site: &reqwest::Url, url: &reqwest::Url) -> bool {
    site.scheme() == url.scheme()
        && match (site.host_str(), url.host_str()) {
            (Some(site_host), Some(url_host)) if site_host.eq_ignore_ascii_case(url_host) => {
                site.port_or_known_default() == url.port_or_known_default()
            }
            _ => false,
        }
}

fn within_caps(json: &LooksJson) -> Result<(), String> {
    let mut pictures = 0usize;
    for (code, base) in json.entries() {
        if !(1..=Looks::MAX_CELLS).contains(&base.w) || !(1..=Looks::MAX_CELLS).contains(&base.h) {
            return Err(format!(
                "{code}: a look is at most {} cells on a side",
                Looks::MAX_CELLS
            ));
        }
        for (set, urls) in [("hd", &base.hd), ("classic", &base.classic)] {
            if urls.len() > Looks::MAX_SET {
                return Err(format!(
                    "{code}: the {set} set holds at most {} pictures",
                    Looks::MAX_SET
                ));
            }
        }
        pictures += base.hd.len() + base.classic.len();
        if pictures > Looks::MAX_PICTURES {
            return Err(format!(
                "the looks answer holds at most {} pictures",
                Looks::MAX_PICTURES
            ));
        }
    }
    Ok(())
}

fn read_capped(path: &Path, max: u64) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > max {
        return None;
    }
    std::fs::read(path).ok()
}

fn drop_empty_version(created: bool, folder: &Path) {
    if !created {
        return;
    }
    let empty = std::fs::read_dir(folder).is_ok_and(|mut listing| listing.next().is_none());
    if empty {
        let _ = std::fs::remove_dir(folder);
    }
}

fn drop_other_versions(dir: &Path, version: &str) -> Result<(), String> {
    let keep = file_name(version)?;
    let listing = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in listing {
        let entry = entry.map_err(|e| format!("{}: {e}", dir.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !prunable(&name, |shown| shown.eq_ignore_ascii_case(&keep)) {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            std::fs::remove_dir_all(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn drop_unlisted<'a>(folder: &Path, listed: impl Iterator<Item = &'a Path>) -> Result<(), String> {
    let listed: HashSet<String> = listed
        .filter_map(Path::file_name)
        .map(|name| name.to_string_lossy().to_ascii_lowercase())
        .collect();
    let listing = std::fs::read_dir(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    for entry in listing {
        let entry = entry.map_err(|e| format!("{}: {e}", folder.display()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !prunable(&name, |shown| listed.contains(&shown.to_ascii_lowercase())) {
            continue;
        }
        let path = entry.path();
        if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        }
    }
    Ok(())
}

fn prunable(name: &str, kept: impl Fn(&str) -> bool) -> bool {
    let shown = name.trim_end_matches(['.', ' ']);
    !(shown.is_empty()
        || shown.eq_ignore_ascii_case("looks.json")
        || shown.eq_ignore_ascii_case("etag")
        || kept(shown))
}

fn decode(bytes: &[u8], decoded: usize) -> Result<Art, String> {
    if bytes.len() > Looks::MAX_PICTURE_BYTES {
        return Err(format!(
            "a look picture is at most {} bytes",
            Looks::MAX_PICTURE_BYTES
        ));
    }
    let features =
        webp::BitstreamFeatures::new(bytes).ok_or_else(|| "not a WebP picture".to_string())?;
    if features.width() > Looks::MAX_PX || features.height() > Looks::MAX_PX {
        return Err(format!(
            "a look picture is at most {} px on a side",
            Looks::MAX_PX
        ));
    }
    let image = webp::Decoder::new(bytes)
        .decode()
        .ok_or_else(|| "not a WebP picture".to_string())?;
    let (width, height) = (image.width(), image.height());
    if width > Looks::MAX_PX || height > Looks::MAX_PX {
        return Err(format!(
            "a look picture is at most {} px on a side",
            Looks::MAX_PX
        ));
    }
    let rgba = if image.is_alpha() {
        image.to_vec()
    } else {
        (image.as_chunks::<3>().0.iter())
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect()
    };
    if rgba.len() != width as usize * height as usize * 4 {
        return Err("not a WebP picture".to_string());
    }
    let mut held = decoded;
    admit_decoded(&mut held, rgba.len())?;
    Ok(Art {
        width,
        height,
        rgba,
    })
}

fn file_name(s: &str) -> Result<String, String> {
    let name: String = s
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '-' | '_' => c,
            _ => '_',
        })
        .collect();
    if name == "." || name == ".." {
        return Err(format!("{name}: would leave the cache"));
    }
    if is_device_name(&name) {
        return Err(format!("{name}: would not be a file"));
    }
    if name.is_empty() || name.ends_with('.') {
        return Err(format!("{name}: would not be a folder"));
    }
    if name.eq_ignore_ascii_case("looks.json") || name.eq_ignore_ascii_case("etag") {
        return Err(format!("{name}: would replace the cache"));
    }
    Ok(name)
}

pub(crate) fn is_device_name(name: &str) -> bool {
    let mut stem = name.trim_end_matches('.');
    loop {
        if stem.is_empty() {
            return false;
        }
        if is_device_stem(stem) {
            return true;
        }
        match stem.rsplit_once('.') {
            Some((next, _)) => stem = next,
            None => return false,
        }
    }
}

fn is_device_stem(stem: &str) -> bool {
    let listed = ["nul", "con", "prn", "aux", "conin$", "conout$", "conin_", "conout_"]
        .iter()
        .any(|device| stem.eq_ignore_ascii_case(device));
    if listed {
        return true;
    }
    let bytes = stem.as_bytes();
    let numbered = |prefix: &[u8]| {
        bytes.len() == prefix.len() + 1
            && bytes
                .get(..prefix.len())
                .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
            && bytes
                .get(prefix.len())
                .is_some_and(|digit| (b'1'..=b'9').contains(digit))
    };
    numbered(b"com") || numbered(b"lpt")
}
