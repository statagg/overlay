use rdev::Key;
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::time::{Duration, SystemTime};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyboardLayout, MAPVK_VK_TO_CHAR, MapVirtualKeyExW, VIRTUAL_KEY,
    VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Action {
    Evaluate,
    Close,
}

pub const COUNT: usize = 2;

impl Action {
    pub const ALL: [Action; COUNT] = [Action::Evaluate, Action::Close];

    pub fn id(self) -> &'static str {
        match self {
            Action::Evaluate => "evaluate",
            Action::Close => "close",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::Evaluate => "Evaluate",
            Action::Close => "Close",
        }
    }

    pub fn what(self) -> &'static str {
        match self {
            Action::Evaluate => "Over an item in D2R: its panel with the price (over nothing: the wiki)",
            Action::Close => "Close the terror zone toast, then the panel",
        }
    }

    pub fn default_binding(self) -> Binding {
        match self {
            Action::Evaluate => Binding { key: Key::F1, ctrl: false, alt: true, shift: false },
            Action::Close => Binding { key: Key::Escape, ctrl: false, alt: false, shift: false },
        }
    }

    pub fn from_id(id: &str) -> Option<Action> {
        Action::ALL.into_iter().find(|action| action.id() == id)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Binding {
    pub key: Key,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

pub type Bindings = [Binding; COUNT];

pub fn defaults() -> Bindings {
    Action::ALL.map(Action::default_binding)
}

const KEYS: &[(Key, u16, &str)] = &[
    (Key::F1, 112, "F1"),
    (Key::F2, 113, "F2"),
    (Key::F3, 114, "F3"),
    (Key::F4, 115, "F4"),
    (Key::F5, 116, "F5"),
    (Key::F6, 117, "F6"),
    (Key::F7, 118, "F7"),
    (Key::F8, 119, "F8"),
    (Key::F9, 120, "F9"),
    (Key::F10, 121, "F10"),
    (Key::F11, 122, "F11"),
    (Key::F12, 123, "F12"),
    (Key::Unknown(124), 124, "F13"),
    (Key::Unknown(125), 125, "F14"),
    (Key::Unknown(126), 126, "F15"),
    (Key::Unknown(127), 127, "F16"),
    (Key::Unknown(128), 128, "F17"),
    (Key::Unknown(129), 129, "F18"),
    (Key::Unknown(130), 130, "F19"),
    (Key::Unknown(131), 131, "F20"),
    (Key::Unknown(132), 132, "F21"),
    (Key::Unknown(133), 133, "F22"),
    (Key::Unknown(134), 134, "F23"),
    (Key::Unknown(135), 135, "F24"),
    (Key::Escape, 27, "Esc"),
    (Key::KeyA, 65, "A"),
    (Key::KeyB, 66, "B"),
    (Key::KeyC, 67, "C"),
    (Key::KeyD, 68, "D"),
    (Key::KeyE, 69, "E"),
    (Key::KeyF, 70, "F"),
    (Key::KeyG, 71, "G"),
    (Key::KeyH, 72, "H"),
    (Key::KeyI, 73, "I"),
    (Key::KeyJ, 74, "J"),
    (Key::KeyK, 75, "K"),
    (Key::KeyL, 76, "L"),
    (Key::KeyM, 77, "M"),
    (Key::KeyN, 78, "N"),
    (Key::KeyO, 79, "O"),
    (Key::KeyP, 80, "P"),
    (Key::KeyQ, 81, "Q"),
    (Key::KeyR, 82, "R"),
    (Key::KeyS, 83, "S"),
    (Key::KeyT, 84, "T"),
    (Key::KeyU, 85, "U"),
    (Key::KeyV, 86, "V"),
    (Key::KeyW, 87, "W"),
    (Key::KeyX, 88, "X"),
    (Key::KeyY, 89, "Y"),
    (Key::KeyZ, 90, "Z"),
    (Key::Num0, 48, "0"),
    (Key::Num1, 49, "1"),
    (Key::Num2, 50, "2"),
    (Key::Num3, 51, "3"),
    (Key::Num4, 52, "4"),
    (Key::Num5, 53, "5"),
    (Key::Num6, 54, "6"),
    (Key::Num7, 55, "7"),
    (Key::Num8, 56, "8"),
    (Key::Num9, 57, "9"),
    (Key::Kp0, 96, "Num0"),
    (Key::Kp1, 97, "Num1"),
    (Key::Kp2, 98, "Num2"),
    (Key::Kp3, 99, "Num3"),
    (Key::Kp4, 100, "Num4"),
    (Key::Kp5, 101, "Num5"),
    (Key::Kp6, 102, "Num6"),
    (Key::Kp7, 103, "Num7"),
    (Key::Kp8, 104, "Num8"),
    (Key::Kp9, 105, "Num9"),
    (Key::KpPlus, 107, "NumPlus"),
    (Key::KpMinus, 109, "NumMinus"),
    (Key::KpMultiply, 106, "NumMultiply"),
    (Key::KpDivide, 111, "NumDivide"),
    (Key::KpDelete, 110, "NumDecimal"),
    (Key::Tab, 9, "Tab"),
    (Key::CapsLock, 20, "CapsLock"),
    (Key::Space, 32, "Space"),
    (Key::Return, 13, "Enter"),
    (Key::Backspace, 8, "Backspace"),
    (Key::Insert, 45, "Insert"),
    (Key::Delete, 46, "Delete"),
    (Key::Home, 36, "Home"),
    (Key::End, 35, "End"),
    (Key::PageUp, 33, "PageUp"),
    (Key::PageDown, 34, "PageDown"),
    (Key::UpArrow, 38, "Up"),
    (Key::DownArrow, 40, "Down"),
    (Key::LeftArrow, 37, "Left"),
    (Key::RightArrow, 39, "Right"),
    (Key::PrintScreen, 44, "PrintScreen"),
    (Key::ScrollLock, 145, "ScrollLock"),
    (Key::Pause, 19, "Pause"),
    (Key::NumLock, 144, "NumLock"),
    (Key::BackQuote, 192, "Backquote"),
    (Key::Minus, 189, "Minus"),
    (Key::Equal, 187, "Equal"),
    (Key::LeftBracket, 219, "BracketLeft"),
    (Key::RightBracket, 221, "BracketRight"),
    (Key::SemiColon, 186, "Semicolon"),
    (Key::Quote, 222, "Quote"),
    (Key::BackSlash, 220, "Backslash"),
    (Key::IntlBackslash, 226, "IntlBackslash"),
    (Key::Comma, 188, "Comma"),
    (Key::Dot, 190, "Period"),
    (Key::Slash, 191, "Slash"),
    (Key::Unknown(223), 223, "Oem8"),
];

pub const CTRL_LEFT: u8 = 1;
pub const CTRL_RIGHT: u8 = 2;
pub const ALT_LEFT: u8 = 4;
pub const ALT_RIGHT: u8 = 8;
pub const SHIFT_LEFT: u8 = 16;
pub const SHIFT_RIGHT: u8 = 32;
pub const WIN: u8 = 64;

pub fn modifiers_now() -> u8 {
    const SIDES: [(VIRTUAL_KEY, u8); 8] = [
        (VK_LCONTROL, CTRL_LEFT),
        (VK_RCONTROL, CTRL_RIGHT),
        (VK_LMENU, ALT_LEFT),
        (VK_RMENU, ALT_RIGHT),
        (VK_LSHIFT, SHIFT_LEFT),
        (VK_RSHIFT, SHIFT_RIGHT),
        (VK_LWIN, WIN),
        (VK_RWIN, WIN),
    ];
    let mut held = 0;
    for (vk, bit) in SIDES {
        if unsafe { GetAsyncKeyState(vk as i32) } < 0 {
            held |= bit;
        }
    }
    held
}

pub fn code(key: Key) -> u32 {
    KEYS.iter().position(|(k, ..)| *k == key).map_or(0, |i| i as u32 + 1)
}

pub fn code_of_vk(vk: u32) -> u32 {
    KEYS.iter().position(|(_, code, _)| u32::from(*code) == vk).map_or(0, |i| i as u32 + 1)
}

fn key_name(key: Key) -> Option<&'static str> {
    KEYS.iter().find(|(k, ..)| *k == key).map(|(.., name)| *name)
}

fn vk(key: Key) -> Option<u16> {
    KEYS.iter().find(|(k, ..)| *k == key).map(|(_, vk, _)| *vk)
}

pub fn by_vk() -> Vec<(u16, &'static str, String)> {
    KEYS.iter().map(|(key, vk, name)| (*vk, *name, shown_key(*key))).collect()
}

fn punctuation(key: Key) -> bool {
    matches!(vk(key), Some(186..=192 | 219..=223 | 226))
}

fn us_char(key: Key) -> Option<char> {
    Some(match key {
        Key::BackQuote => '`',
        Key::Minus => '-',
        Key::Equal => '=',
        Key::LeftBracket => '[',
        Key::RightBracket => ']',
        Key::SemiColon => ';',
        Key::Quote => '\'',
        Key::BackSlash | Key::IntlBackslash => '\\',
        Key::Comma => ',',
        Key::Dot => '.',
        Key::Slash => '/',
        _ => return None,
    })
}

fn layout_name(key: Key, printed: char) -> Option<String> {
    let latin = printed.is_ascii_graphic() || ('\u{a1}'..'\u{250}').contains(&printed);
    if !punctuation(key) || !latin || us_char(key) == Some(printed) {
        return None;
    }
    let mut upper = printed.to_uppercase();
    Some(match (upper.next(), upper.next()) {
        (Some(one), None) => one.to_string(),
        _ => printed.to_string(),
    })
}

fn printed(vk: u16) -> Option<char> {
    let code = unsafe {
        let thread = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
        MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_CHAR, GetKeyboardLayout(thread))
    };
    char::from_u32(code & 0xffff).filter(|c| *c != '\0')
}

pub fn shown_key(key: Key) -> String {
    let name = key_name(key).map_or_else(|| format!("{key:?}"), str::to_string);
    if !punctuation(key) {
        return name;
    }
    (vk(key).and_then(printed)).and_then(|c| layout_name(key, c)).unwrap_or(name)
}

impl Binding {
    fn pack(self) -> u32 {
        code(self.key) | ((self.ctrl as u32) << 16) | ((self.alt as u32) << 17) | ((self.shift as u32) << 18)
    }

    fn unpack(packed: u32) -> Option<Binding> {
        let code = (packed & 0xffff) as usize;
        let (key, ..) = KEYS.get(code.checked_sub(1)?)?;
        Some(Binding {
            key: *key,
            ctrl: packed & (1 << 16) != 0,
            alt: packed & (1 << 17) != 0,
            shift: packed & (1 << 18) != 0,
        })
    }

    fn bare(self) -> bool {
        !self.ctrl && !self.alt && !self.shift
    }

    fn modifiers(self) -> String {
        [(self.ctrl, "Ctrl+"), (self.alt, "Alt+"), (self.shift, "Shift+")]
            .into_iter()
            .filter_map(|(on, name)| on.then_some(name))
            .collect()
    }

    pub fn shown(self) -> String {
        self.modifiers() + &shown_key(self.key)
    }
}

impl std::fmt::Display for Binding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.modifiers())?;
        match key_name(self.key) {
            Some(name) => f.write_str(name),
            None => write!(f, "{:?}", self.key),
        }
    }
}

impl std::str::FromStr for Binding {
    type Err = String;

    fn from_str(text: &str) -> Result<Binding, String> {
        let parts: Vec<&str> = text.split('+').map(str::trim).collect();
        let Some((last, modifiers)) = parts.split_last().filter(|(last, _)| !last.is_empty()) else {
            return Err(format!("\"{text}\" names no key"));
        };
        let mut binding = Binding { key: Key::Escape, ctrl: false, alt: false, shift: false };
        for modifier in modifiers {
            let flag = match modifier.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => &mut binding.ctrl,
                "alt" => &mut binding.alt,
                "shift" => &mut binding.shift,
                _ => return Err(format!("\"{modifier}\" in \"{text}\" isn't Ctrl, Alt or Shift")),
            };
            if *flag {
                return Err(format!("\"{text}\" names {modifier} twice"));
            }
            *flag = true;
        }
        let name = if last.eq_ignore_ascii_case("escape") { "Esc" } else { last };
        binding.key = match KEYS.iter().find(|(.., known)| known.eq_ignore_ascii_case(name)) {
            Some((key, ..)) => *key,
            None if ["ctrl", "control", "alt", "shift"].contains(&name.to_ascii_lowercase().as_str()) => {
                return Err(format!("\"{text}\" is only modifiers: a key goes with them"));
            }
            None => return Err(format!("\"{last}\" in \"{text}\" isn't a key known here")),
        };
        Ok(binding)
    }
}

static BOUND: [AtomicU32; COUNT] = [const { AtomicU32::new(0) }; COUNT];

pub fn bound(action: Action) -> Binding {
    Binding::unpack(BOUND[action as usize].load(Relaxed)).unwrap_or_else(|| action.default_binding())
}

pub fn current() -> Bindings {
    Action::ALL.map(bound)
}

pub fn label(action: Action) -> String {
    bound(action).shown()
}

pub fn set(bindings: &Bindings) {
    for (i, binding) in bindings.iter().enumerate() {
        BOUND[i].store(binding.pack(), Relaxed);
    }
}

pub fn pressed(code: u32, modifiers: u8) -> Option<Action> {
    if code == 0 || modifiers & WIN != 0 {
        return None;
    }
    let held = |left, right| (modifiers & (left | right) != 0) as u32;
    let packed = code
        | (held(CTRL_LEFT, CTRL_RIGHT) << 16)
        | (held(ALT_LEFT, ALT_RIGHT) << 17)
        | (held(SHIFT_LEFT, SHIFT_RIGHT) << 18);
    let bound = |action: Action| {
        let bound = BOUND[action as usize].load(Relaxed);
        if bound == 0 { action.default_binding().pack() } else { bound }
    };
    let esc_close = || {
        let ctrl = packed & (1 << 16) != 0;
        (code == self::code(Key::Escape) && !ctrl && bound(Action::Close) == code).then_some(Action::Close)
    };
    (Action::ALL.into_iter()).find(|&action| bound(action) == packed).or_else(esc_close)
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Problem {
    pub action: &'static str,
    pub blocks: bool,
    pub text: String,
}

pub fn forbidden(binding: &Binding) -> Option<&'static str> {
    let b = binding;
    match b.key {
        Key::F4 if b.alt => Some("Alt+F4 closes the window"),
        Key::Tab if b.alt => Some("Alt+Tab switches windows"),
        Key::Escape if b.ctrl && b.shift => Some("Ctrl+Shift+Esc opens the Task Manager"),
        Key::Escape if b.ctrl => Some("Ctrl+Esc opens the Start menu"),
        Key::Escape if b.alt => Some("Alt+Esc switches windows"),
        Key::Delete | Key::KpDelete if b.ctrl && b.alt => Some("Ctrl+Alt+Delete is Windows' own"),
        Key::Space if b.alt && !b.ctrl && !b.shift => Some("Alt+Space opens the window's menu"),
        _ => None,
    }
}

pub fn problems(bindings: &Bindings) -> Vec<Problem> {
    let mut problems = Vec::new();
    let actions = Action::ALL.as_slice();
    for &action in actions {
        let binding = bindings[action as usize];
        let shown = binding.shown();
        if let Some(why) = forbidden(&binding) {
            problems.push(Problem { action: action.id(), blocks: true, text: format!("{why}: not this one") });
        }
        let same: Vec<&str> = (actions.iter())
            .filter(|&&other| other != action && bindings[other as usize] == binding)
            .map(|other| other.name())
            .collect();
        if !same.is_empty() {
            problems.push(Problem {
                action: action.id(),
                blocks: true,
                text: format!("{shown} is {}'s too", same.join(" and ")),
            });
        }
        if binding.bare() && action != Action::Close {
            problems.push(Problem {
                action: action.id(),
                blocks: false,
                text: format!("No Ctrl, Alt or Shift: while D2R is in front the game never gets {shown}"),
            });
        }
        if binding.bare() && action == Action::Close && binding.key != Key::Escape {
            problems.push(Problem {
                action: action.id(),
                blocks: false,
                text: format!(
                    "Acts in every window: typing {shown} anywhere closes the toast or the panel"
                ),
            });
        }
    }
    problems
}

const SETTINGS_DIR: &str = "Stata.gg Overlay";

fn appdata() -> Option<PathBuf> {
    std::env::var_os("APPDATA").filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

pub const SETTINGS_MAX: u64 = 1024 * 1024;

pub fn settings_path() -> Option<PathBuf> {
    Some(appdata()?.join(SETTINGS_DIR).join("settings.json"))
}

pub fn settings_object(text: &str) -> Result<Map<String, Value>, String> {
    let value: Value =
        serde_json::from_str(text.strip_prefix('\u{feff}').unwrap_or(text)).map_err(|e| format!("not JSON: {e}"))?;
    match value {
        Value::Object(object) => Ok(object),
        _ => Err("not a JSON object".into()),
    }
}

pub fn settings_at(path: &Path) -> Result<Option<Map<String, Value>>, String> {
    let bytes = match crate::read_capped(path, SETTINGS_MAX) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.kind() == std::io::ErrorKind::FileTooLarge => {
            println!("[Files] {} not read: {e}", path.display());
            return Ok(None);
        }
        Err(e) => return Err(e.to_string()),
    };
    let text = String::from_utf8(bytes).map_err(|_| "not UTF-8 text".to_string())?;
    settings_object(&text).map(Some)
}

const VERSION: u64 = 1;

pub fn parse(text: &str) -> Result<(Bindings, Vec<String>), String> {
    let object = settings_object(text)?;
    match object.get("version").map(Value::as_u64) {
        None | Some(Some(VERSION)) => {}
        Some(Some(version)) => return Err(format!("version {version}, this build reads {VERSION}")),
        Some(None) => return Err("its version isn't a number".into()),
    }
    let mut bindings = defaults();
    let mut notes = Vec::new();
    let hotkeys = match object.get("hotkeys") {
        None => return Ok((bindings, notes)),
        Some(Value::Object(hotkeys)) => hotkeys,
        Some(_) => return Err("\"hotkeys\" isn't an object".into()),
    };
    for (id, value) in hotkeys {
        let Some(action) = Action::from_id(id) else {
            continue;
        };
        let default = action.default_binding();
        let parsed = match value.as_str() {
            Some(text) => text.parse::<Binding>(),
            None => Err(format!("{value} isn't a string")),
        };
        match parsed {
            Ok(binding) => match forbidden(&binding) {
                Some(why) => notes.push(format!("{}: {why}, so {default}", action.name())),
                None => bindings[action as usize] = binding,
            },
            Err(e) => notes.push(format!("{}: {e}, so {default}", action.name())),
        }
    }
    for problem in problems(&bindings).into_iter().filter(|p| p.blocks) {
        notes.push(format!("{}: {}", Action::from_id(problem.action).map_or("", Action::name), problem.text));
    }
    Ok((bindings, notes))
}

pub fn to_json(bindings: &Bindings, before: Option<&str>) -> String {
    let object = before.and_then(|text| settings_object(text).ok()).unwrap_or_default();
    with_bindings(object, bindings)
}

fn with_bindings(mut object: Map<String, Value>, bindings: &Bindings) -> String {
    let mut hotkeys = match object.remove("hotkeys") {
        Some(Value::Object(hotkeys)) => hotkeys,
        _ => Map::new(),
    };
    for action in Action::ALL {
        hotkeys.insert(action.id().to_string(), Value::String(bindings[action as usize].to_string()));
    }
    object.insert("version".into(), VERSION.into());
    object.insert("hotkeys".into(), Value::Object(hotkeys));
    serde_json::to_string_pretty(&Value::Object(object)).unwrap_or_default() + "\n"
}

pub fn load(path: &Path) -> (Bindings, Vec<String>) {
    let text = match crate::read_capped_text(path, SETTINGS_MAX) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return (defaults(), vec![format!("No {}: the default keys", path.display())]);
        }
        Err(e) => {
            return (defaults(), vec![format!("{} unreadable ({e}): the default keys", path.display())]);
        }
    };
    match parse(&text) {
        Ok((bindings, notes)) => {
            let notes = notes.into_iter().map(|note| format!("{}: {note}", path.display())).collect();
            (bindings, notes)
        }
        Err(e) => (
            defaults(),
            vec![format!(
                "{} unreadable ({e}): the default keys; the file is left as it is until keys are saved in Settings",
                path.display()
            )],
        ),
    }
}

pub fn save(path: &Path, bindings: &Bindings) -> Result<(), String> {
    if let Some(problem) = problems(bindings).into_iter().find(|p| p.blocks) {
        return Err(problem.text);
    }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let object = match settings_at(path) {
        Ok(object) => object.unwrap_or_default(),
        Err(_) => Map::from_iter([(crate::captures::SETTING.to_string(), Value::Bool(false))]),
    };
    let text = with_bindings(object, bindings);
    let new = path.with_extension("json.new");
    std::fs::write(&new, text).map_err(|e| format!("{}: {e}", new.display()))?;
    std::fs::rename(&new, path).map_err(|e| format!("{}: {e}", path.display()))
}

const POLL: Duration = Duration::from_secs(2);

pub fn load_at_start() {
    crate::captures::take_up(settings_path().as_deref(), false);
    crate::realm::take_up(settings_path().as_deref(), false);
    let Some(path) = settings_path() else {
        println!("[Hotkeys] No APPDATA folder: the default keys");
        set(&defaults());
        return;
    };
    let (bindings, notes) = load(&path);
    for note in notes {
        println!("[Hotkeys] {note}");
    }
    set(&bindings);
}

fn file_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

pub fn watch(changed: impl Fn() + Send + 'static) {
    let Some(path) = settings_path() else {
        return;
    };
    std::thread::spawn(move || {
        let mut seen = file_time(&path);
        loop {
            std::thread::sleep(POLL);
            let now = file_time(&path);
            if now == seen {
                continue;
            }
            seen = now;
            crate::captures::take_up(Some(&path), true);
            crate::realm::take_up(Some(&path), true);
            let (bindings, notes) = load(&path);
            for note in notes {
                println!("[Hotkeys] {note}");
            }
            let before = current();
            set(&bindings);
            let after = current();
            let changes: Vec<String> = (Action::ALL.iter())
                .filter(|action| before[**action as usize] != after[**action as usize])
                .map(|action| format!("{} {} -> {}", action.name(), before[*action as usize], after[*action as usize]))
                .collect();
            if changes.is_empty() {
                println!("[Hotkeys] {} read again: the same keys", path.display());
            } else {
                println!("[Hotkeys] {} read again: {}", path.display(), changes.join(", "));
                changed();
            }
        }
    });
}
