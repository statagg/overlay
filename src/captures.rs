use serde_json::{Map, Value};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::SystemTime;

pub const DIR: &str = "captures";
pub const KEPT: usize = 500;
pub(crate) const SETTING: &str = "save_captures";

static SAVING: AtomicBool = AtomicBool::new(true);

pub fn saving() -> bool {
    SAVING.load(Relaxed)
}

fn on_in(object: &Map<String, Value>) -> bool {
    !matches!(object.get(SETTING), Some(Value::Bool(false)))
}

fn read(path: &Path) -> Result<bool, String> {
    crate::hotkeys::settings_at(path).map(|object| object.as_ref().is_none_or(on_in))
}

pub fn setting_at(path: &Path) -> bool {
    read(path).unwrap_or(false)
}

pub fn take_up(path: Option<&Path>, said_before: bool) {
    let read = path.map_or(Ok(true), read);
    let on = *read.as_ref().unwrap_or(&false);
    let was = SAVING.swap(on, Relaxed);
    if said_before && was == on {
        return;
    }
    match read {
        Ok(true) => println!("[Captures] Tooltip captures saved to {DIR}/ (the newest {KEPT} kept)"),
        Ok(false) => println!("[Captures] Tooltip captures off (Settings): nothing saved to {DIR}/"),
        Err(why) => println!(
            "[Captures] Tooltip captures off: {} can't be read as settings ({why}), so nothing is saved \
             to {DIR}/ and the file is left as it is",
            path.map_or_else(String::new, |path| path.display().to_string())
        ),
    }
}

pub fn save_setting(path: &Path, on: bool) -> Result<(), String> {
    save_value(path, SETTING, Value::Bool(on))
}

pub fn save_value(path: &Path, key: &str, value: Value) -> Result<(), String> {
    let mut object = crate::hotkeys::settings_at(path)
        .map_err(|why| {
            format!(
                "{} can't be read as settings ({why}), so it is left as it is: correct it, or save the \
                 keys in Settings to write it anew",
                path.display()
            )
        })?
        .unwrap_or_default();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    object.insert(key.into(), value);
    let text = serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_default() + "\n";
    let new = path.with_extension("json.new");
    std::fs::write(&new, text).map_err(|e| format!("{}: {e}", new.display()))?;
    std::fs::rename(&new, path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn save(jpeg: &[u8]) -> Option<std::path::PathBuf> {
    if !saving() {
        return None;
    }
    if let Err(e) = std::fs::create_dir_all(DIR) {
        eprintln!("Failed to make {DIR}/: {e}");
        return None;
    }
    let timestamp = chrono::Local::now().format("%Y%m%d_%H%M%S").to_string();
    let filename = format!("{DIR}/capture_{timestamp}.jpg");
    let written = match std::fs::write(&filename, jpeg) {
        Ok(()) => {
            println!("Tooltip picture saved to {}", filename);
            Some(filename.into())
        }
        Err(e) => {
            eprintln!("Failed to save tooltip picture {}: {}", filename, e);
            None
        }
    };
    std::thread::spawn(|| match prune(Path::new(DIR), KEPT) {
        Ok(0) => {}
        Ok(deleted) => println!("[Captures] {deleted} older captures deleted (the newest {KEPT} kept)"),
        Err(e) => eprintln!("[Captures] {DIR}/ not tidied: {e}"),
    });
    written
}

pub fn is_capture(name: &str) -> bool {
    let Some(stamp) = name.strip_prefix("capture_").and_then(|n| n.strip_suffix(".jpg")) else {
        return false;
    };
    let bytes = stamp.as_bytes();
    bytes.len() == 15
        && bytes.iter().enumerate().all(|(i, b)| if i == 8 { *b == b'_' } else { b.is_ascii_digit() })
}

pub fn prune(dir: &Path, keep: usize) -> std::io::Result<usize> {
    let mut captures: Vec<(SystemTime, String)> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_capture(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_file() {
            captures.push((meta.modified().unwrap_or(SystemTime::UNIX_EPOCH), name));
        }
    }
    if captures.len() <= keep {
        return Ok(0);
    }
    captures.sort_unstable_by(|a, b| b.cmp(a));
    let mut deleted = 0;
    for (_, name) in &captures[keep..] {
        if std::fs::remove_file(dir.join(name)).is_ok() {
            deleted += 1;
        }
    }
    Ok(deleted)
}
