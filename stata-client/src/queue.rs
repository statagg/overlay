use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{Item, Listing};

const FIRST_DELAY: u64 = 30;
const MAX_DELAY: u64 = 30 * 60;
const FAILED_KEEP: usize = 50;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Entry {
    pub key: String,
    pub item: Item,
    pub attempts: u32,
    pub next_attempt: u64,
    pub last_error: String,
}

#[derive(Clone)]
pub(crate) struct Queue {
    dir: PathBuf,
}

pub(crate) fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn delay(attempts: u32) -> u64 {
    FIRST_DELAY
        .saturating_mul(1 << attempts.saturating_sub(1).min(20))
        .min(MAX_DELAY)
}

pub(crate) fn next_attempt(now: u64, attempts: u32, wait: u64) -> u64 {
    now.saturating_add(delay(attempts).max(wait))
}

pub(crate) fn is_file_name(key: &str) -> bool {
    if key.is_empty() || key == "." || key == ".." || key.contains('/') || key.contains('\\') {
        return false;
    }
    if crate::looks::is_device_name(key) {
        return false;
    }
    let mut parts = Path::new(key).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(name)), None) => name.to_str() == Some(key),
        _ => false,
    }
}

impl Queue {
    pub fn new(dir: impl Into<PathBuf>) -> Queue {
        Queue { dir: dir.into() }
    }

    fn path(&self, key: &str, extension: &str) -> io::Result<PathBuf> {
        if !is_file_name(key) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a queue key may only name its own file",
            ));
        }
        Ok(self.dir.join(format!("{key}.{extension}")))
    }

    pub fn push(&self, listing: &Listing, error: &str, now: u64, wait: u64) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        fs::write(self.path(&listing.key, "webp")?, &listing.crop)?;
        self.save(&Entry {
            key: listing.key.clone(),
            item: listing.item.clone(),
            attempts: 1,
            next_attempt: next_attempt(now, 1, wait),
            last_error: error.to_string(),
        })
    }

    fn save(&self, entry: &Entry) -> io::Result<()> {
        let json = serde_json::to_vec_pretty(entry).map_err(io::Error::other)?;
        let temporary = self.path(&entry.key, "json.tmp")?;
        fs::write(&temporary, json)?;
        fs::rename(&temporary, self.path(&entry.key, "json")?)
    }

    pub fn due(&self, now: u64) -> io::Result<Vec<Entry>> {
        let listing = match fs::read_dir(&self.dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(e),
        };
        let mut due = Vec::new();
        for path in listing {
            let path = path?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            let json = path.extension().is_some_and(|ext| ext == "json") || name == Some(".json");
            if !json {
                continue;
            }
            if name == Some(".json") {
                self.aside(&path);
                continue;
            }
            let stem = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or("");
            if !is_file_name(stem) {
                let _ = self.discard(&path);
                continue;
            }
            let too_big = fs::metadata(&path).is_ok_and(|meta| meta.len() > 1_048_576);
            if too_big {
                self.aside(&path);
                continue;
            }
            let read = fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|json| serde_json::from_slice::<Entry>(&json).map_err(|e| e.to_string()));
            match read {
                Ok(entry) => {
                    if stem != entry.key {
                        eprintln!(
                            "[Stata] Unreadable queue entry {}: its key does not name this file",
                            path.display()
                        );
                        self.aside(&path);
                    } else if entry.next_attempt <= now {
                        due.push(entry);
                    }
                }
                Err(e) => {
                    eprintln!("[Stata] Unreadable queue entry {}: {}", path.display(), e);
                    self.aside(&path);
                }
            }
        }
        due.sort_by_key(|entry| entry.next_attempt);
        Ok(due)
    }

    pub fn crop(&self, key: &str) -> io::Result<Vec<u8>> {
        let path = self.path(key, "webp")?;
        let meta = fs::metadata(&path)?;
        if meta.len() > crate::MAX_CROP_BYTES as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the tooltip picture is too large",
            ));
        }
        let bytes = fs::read(&path)?;
        if bytes.len() > crate::MAX_CROP_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the tooltip picture is too large",
            ));
        }
        Ok(bytes)
    }

    pub fn failed_again(&self, entry: &Entry, error: &str, now: u64, wait: u64) -> io::Result<()> {
        let attempts = entry.attempts.saturating_add(1);
        self.save(&Entry {
            attempts,
            next_attempt: next_attempt(now, attempts, wait),
            last_error: error.to_string(),
            ..entry.clone()
        })
    }

    pub fn remove(&self, key: &str) -> io::Result<()> {
        fs::remove_file(self.path(key, "json")?)?;
        match fs::remove_file(self.path(key, "webp")?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }

    pub fn clear(&self) -> io::Result<usize> {
        let listing = match fs::read_dir(&self.dir) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(e) => return Err(e),
        };
        let mut deleted = 0;
        for path in listing {
            let path = path?.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            let entry = name.ends_with(".json");
            if !(entry || name.ends_with(".webp") || name.ends_with(".json.tmp")) {
                continue;
            }
            match remove_whatever(&path) {
                Ok(()) if entry => deleted += 1,
                Ok(()) => {}
                Err(e) => eprintln!("[Stata] Queue entry not deleted {}: {}", path.display(), e),
            }
        }
        Ok(deleted)
    }

    pub fn give_up(&self, entry: &Entry, error: &str) -> io::Result<()> {
        self.save(&Entry {
            last_error: error.to_string(),
            ..entry.clone()
        })?;
        let json = self.path(&entry.key, "json")?;
        if self.move_with_crop(&json).is_err() {
            for path in [json, self.path(&entry.key, "webp")?] {
                if path.exists() {
                    remove_whatever(&path)?;
                }
            }
        }
        Ok(())
    }

    pub fn keep_refused(&self, listing: &Listing, error: &str, now: u64) -> io::Result<()> {
        self.push(listing, error, now, 0)?;
        let entry = Entry {
            key: listing.key.clone(),
            item: listing.item.clone(),
            attempts: 1,
            next_attempt: now,
            last_error: error.to_string(),
        };
        self.give_up(&entry, error)
    }

    fn move_with_crop(&self, path: &Path) -> io::Result<()> {
        let crop = Self::sibling_webp(path);
        self.move_to_failed(path)?;
        if let Some(crop) = crop
            && crop.exists()
            && self.move_to_failed(&crop).is_err()
            && crop.exists()
        {
            fs::remove_file(crop)?;
        }
        Ok(())
    }

    fn sibling_webp(path: &Path) -> Option<PathBuf> {
        let stem = path.file_stem().and_then(|stem| stem.to_str())?;
        if !is_file_name(stem) {
            return None;
        }
        let picture = format!("{stem}.webp");
        if !is_file_name(&picture) {
            return None;
        }
        let sibling = path.with_file_name(picture);
        (sibling.parent() == path.parent()).then_some(sibling)
    }

    fn move_to_failed(&self, path: &Path) -> io::Result<()> {
        let failed = self.dir.join("failed");
        fs::create_dir_all(&failed)?;
        fs::rename(path, failed.join(path.file_name().unwrap_or_default()))?;
        self.trim_failed()
    }

    fn discard(&self, path: &Path) -> io::Result<()> {
        let picture = Self::sibling_webp(path);
        self.discard_one(path)?;
        if let Some(picture) = picture && picture.exists() {
            self.discard_one(&picture)?;
        }
        Ok(())
    }

    fn discard_one(&self, path: &Path) -> io::Result<()> {
        let failed = self.dir.join("failed");
        fs::create_dir_all(&failed)?;
        let dest = failed.join(path.file_name().unwrap_or_default());
        if fs::rename(path, &dest).is_err() {
            remove_whatever(path)?;
            return Ok(());
        }
        self.trim_failed()
    }

    fn aside(&self, path: &Path) {
        if self.move_with_crop(path).is_ok() || self.discard(path).is_ok() {
            return;
        }
        eprintln!(
            "[Stata] Queue entry not moved aside {}: it stays until it can be",
            path.display()
        );
    }

    fn trim_failed(&self) -> io::Result<()> {
        let failed = self.dir.join("failed");
        let listing = match fs::read_dir(&failed) {
            Ok(listing) => listing,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let mut jsons = Vec::new();
        for entry in listing {
            let entry = entry?;
            let path = entry.path();
            let name = path.file_name().and_then(|name| name.to_str());
            let json = path.extension().is_some_and(|ext| ext == "json") || name == Some(".json");
            if !json {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            if !meta.is_file() {
                if meta.is_dir() {
                    let _ = fs::remove_dir_all(&path);
                }
                continue;
            }
            let Ok(modified) = meta.modified() else { continue };
            jsons.push((modified, path));
        }
        if jsons.len() <= FAILED_KEEP {
            return Ok(());
        }
        jsons.sort_by_key(|(modified, _)| *modified);
        let drop_count = jsons.len() - FAILED_KEEP;
        for (_, path) in jsons.into_iter().take(drop_count) {
            if remove_whatever(&path).is_err() {
                eprintln!("[Stata] Old queue entry not removed {}", path.display());
                continue;
            }
            if let Some(picture) = Self::sibling_webp(&path) && picture.exists() {
                let _ = remove_whatever(&picture);
            }
        }
        Ok(())
    }
}

pub fn clear_queue(dir: impl Into<PathBuf>) -> io::Result<usize> {
    let dir = dir.into();
    let reports = crate::reports::ReportQueue::new(dir.join("reports")).clear()?;
    Ok(Queue::new(dir).clear()? + reports)
}

fn remove_whatever(path: &Path) -> io::Result<()> {
    if path.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}
