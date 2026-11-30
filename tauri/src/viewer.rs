use crate::bridge::lock;
use crate::{log, wide};
use bazar_core::captures;
use bazar_core::hotkeys::{self, Bindings, Problem};
use bazar_core::realm::{self, Realm};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::os::windows::io::AsRawHandle;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM,
};
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
};
use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
use windows_sys::Win32::System::Threading::{
    CreateEventW, CreateMutexW, GetCurrentProcessId, OpenMutexW, OpenProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW, SYNCHRONIZATION_SYNCHRONIZE,
    SetEvent, WaitForSingleObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, GetWindowThreadProcessId, InternalGetWindowText,
    IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
};
use windows_sys::core::BOOL;

pub const ARG: &str = "--log-viewer";
const LABEL: &str = "log-viewer";
const TITLE: &str = "Stata.gg Overlay log";
const VIEWER_MUTEX: &str = "gg.stata.bazar-log-viewer";
static CLAIMED: AtomicUsize = AtomicUsize::new(0);
static REBUILT: AtomicU32 = AtomicU32::new(0);

static VIEWER: crate::crash::Recovery = crate::crash::Recovery {
    name: "log viewer",
    process: "log viewer",
    restarts_var: "BAZAR_VIEWER_RESTARTS",
    rebuild,
    say: |app, line, _| lock(&app.state::<Mutex<Tail>>()).said.push(line.to_string()),
    before_restart: |_| release(),
    gave_up: |app| {
        if CLAIMED.load(Ordering::Relaxed) == 0 && !claim() {
            return app.exit(0);
        }
        set_title(app, &format!("{TITLE} (can't draw: the log is in {})", log::LOG_FILE))
    },
    data_dir: |app| data_dir(&app.config().identifier),
};
const KEPT: usize = 5000;
const TAIL_BYTES: u64 = 8 << 20;
const OVERLAY_EVERY: Duration = Duration::from_secs(1);
const FIND_FOR: Duration = Duration::from_secs(5);
const BACKGROUND: tauri::window::Color = tauri::window::Color(0x12, 0x14, 0x17, 0xff);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Log,
    Settings,
}

impl Tab {
    const ALL: [Tab; 2] = [Tab::Log, Tab::Settings];

    fn name(self) -> &'static str {
        match self {
            Tab::Log => "log",
            Tab::Settings => "settings",
        }
    }

    fn event(self) -> Vec<u16> {
        wide(&format!("{VIEWER_MUTEX}-tab-{}", self.name()))
    }
}

const TAB_ARG: &str = "--tab";
static TAB_EVENTS: std::sync::OnceLock<Vec<(Tab, usize)>> = std::sync::OnceLock::new();

fn tab_asked() -> Option<Tab> {
    let args: Vec<String> = std::env::args().collect();
    let name = (args.iter())
        .position(|arg| arg == TAB_ARG)
        .and_then(|i| args.get(i + 1));
    Tab::ALL.into_iter().find(|tab| Some(tab.name()) == name.map(String::as_str))
}

fn ask_tab(tab: Tab) {
    let name = tab.event();
    unsafe {
        let event = CreateEventW(std::ptr::null(), 0, 0, name.as_ptr());
        if !event.is_null() {
            SetEvent(event);
        }
    }
}

fn tab_wanted() -> Option<Tab> {
    let events = TAB_EVENTS.get()?;
    let mut wanted = None;
    for (tab, event) in events {
        if unsafe { WaitForSingleObject(*event as _, 0) } == WAIT_OBJECT_0 {
            wanted = Some(*tab);
        }
    }
    wanted
}

pub fn open(tab: Tab) {
    spawn(&[ARG, TAB_ARG, tab.name()]);
}

fn spawn(args: &[&str]) {
    let spawned = std::env::current_exe().and_then(|exe| {
        Command::new(exe)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
    });
    match spawned {
        Ok(child) => unsafe {
            AllowSetForegroundWindow(child.id());
        },
        Err(e) => eprintln!("[Tauri] The log viewer didn't start: {e}"),
    }
}

pub fn run(mut context: tauri::Context<tauri::Wry>) {
    if let Some(root) = crate::find_root() {
        crate::enter_root(&root);
    }
    let tab = tab_asked();
    if !claim() {
        if let Some(tab) = tab {
            ask_tab(tab);
        }
        bring_first_to_front();
        return;
    }
    let events = Tab::ALL.map(|tab| {
        let name = tab.event();
        (tab, unsafe { CreateEventW(std::ptr::null(), 0, 0, name.as_ptr()) } as usize)
    });
    let _ = TAB_EVENTS.set(events.into_iter().filter(|(_, event)| *event != 0).collect());
    context.config_mut().app.windows.clear();
    let running = overlay_running();
    tauri::Builder::default()
        .plugin(crate::nav_guard())
        .manage(Mutex::new(Tail::new(running)))
        .invoke_handler(tauri::generate_handler![
            log_lines,
            open_log_file,
            open_logs_folder,
            settings_get,
            settings_check,
            settings_save,
            settings_captures,
            settings_realm
        ])
        .setup(move |app| {
            crate::crash::after_restart(app.handle(), &VIEWER);
            let win = window(app.handle(), LABEL, running, tab.unwrap_or(Tab::Log)).focused(true).build()?;
            crate::crash::watch(&win, &VIEWER);
            Ok(())
        })
        .run(context)
        .expect("error while running the log viewer");
}

fn data_dir(identifier: &str) -> PathBuf {
    let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
    local.join(identifier).join("log-viewer")
}

fn window<'a>(app: &'a AppHandle, label: &str, running: bool, tab: Tab) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("debug/index.html".into()))
        .title(title(running))
        .inner_size(1000.0, 650.0)
        .min_inner_size(480.0, 240.0)
        .resizable(true)
        .background_color(BACKGROUND)
        .initialization_script(format!("window.viewerTab = '{}';", tab.name()))
        .data_directory(data_dir(&app.config().identifier))
}

fn rebuild(app: &AppHandle) -> tauri::Result<String> {
    let dead: Vec<WebviewWindow> = app.webview_windows().into_values().collect();
    let label = format!("{LABEL}-{}", REBUILT.fetch_add(1, Ordering::Relaxed) + 1);
    let running = lock(&app.state::<Mutex<Tail>>()).overlay.0;
    let mut builder = window(app, &label, running, Tab::Log);
    let mut minimized = false;
    if let Some(old) = dead.first() {
        let scale = old.scale_factor().unwrap_or(1.0);
        minimized = old.is_minimized().unwrap_or(false);
        if !minimized
            && let (Ok(at), Ok(size)) = (old.outer_position(), old.inner_size())
        {
            let (at, size) = (at.to_logical::<f64>(scale), size.to_logical::<f64>(scale));
            builder = builder.position(at.x, at.y).inner_size(size.width, size.height);
        }
        builder = builder
            .maximized(old.is_maximized().unwrap_or(false))
            .focused(old.is_focused().unwrap_or(false));
    }
    let win = builder.build()?;
    if minimized {
        let _ = win.minimize();
    }
    crate::crash::watch(&win, &VIEWER);
    for old in dead {
        let _ = old.destroy();
    }
    Ok(label)
}

fn set_title(app: &AppHandle, title: &str) {
    for win in app.webview_windows().values() {
        let _ = win.set_title(title);
    }
}

fn title(overlay_running: bool) -> String {
    if overlay_running {
        TITLE.into()
    } else {
        format!("{TITLE} (the overlay isn't running)")
    }
}

fn claim() -> bool {
    let name = wide(VIEWER_MUTEX);
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if mutex.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(mutex);
            return false;
        }
        CLAIMED.store(mutex as usize, Ordering::Relaxed);
        true
    }
}

fn release() {
    let mutex = CLAIMED.swap(0, Ordering::Relaxed);
    if mutex != 0 {
        unsafe { CloseHandle(mutex as _) };
    }
}

fn overlay_running() -> bool {
    let name = wide(crate::INSTANCE_MUTEX);
    let mutex = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, name.as_ptr()) };
    if mutex.is_null() {
        return false;
    }
    unsafe { CloseHandle(mutex) };
    true
}

fn bring_first_to_front() {
    let started = Instant::now();
    while started.elapsed() < FIND_FOR {
        if let Some(hwnd) = first_viewer() {
            unsafe {
                if IsIconic(hwnd) != 0 {
                    ShowWindow(hwnd, SW_RESTORE);
                }
                SetForegroundWindow(hwnd);
            }
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn first_viewer() -> Option<HWND> {
    unsafe extern "system" fn each(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut buf = [0u16; 128];
        let len = unsafe { InternalGetWindowText(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if !String::from_utf16_lossy(&buf[..len.max(0) as usize]).starts_with(TITLE) {
            return 1;
        }
        let mut pid = 0;
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        let ours = std::env::current_exe().ok().and_then(|exe| exe.file_name().map(|name| name.to_owned()));
        let theirs = process_path(pid).and_then(|path| path.file_name().map(|name| name.to_owned()));
        if pid == unsafe { GetCurrentProcessId() } || ours.is_none() || theirs != ours {
            return 1;
        }
        unsafe { *(found as *mut HWND) = hwnd };
        0
    }
    let mut found: HWND = std::ptr::null_mut();
    unsafe { EnumWindows(Some(each), &mut found as *mut HWND as LPARAM) };
    (!found.is_null()).then_some(found)
}

pub fn process_path(pid: u32) -> Option<PathBuf> {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        (ok != 0).then(|| PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

#[derive(Serialize, Clone)]
struct Line {
    seq: u64,
    time: String,
    text: String,
    mark: bool,
}

struct Tail {
    file: Option<File>,
    pending: Vec<u8>,
    lines: VecDeque<Line>,
    seq: u64,
    overlay: (bool, Instant),
    said: Vec<String>,
}

impl Tail {
    fn new(overlay_running: bool) -> Self {
        Tail {
            file: None,
            pending: Vec::new(),
            lines: VecDeque::new(),
            seq: 0,
            overlay: (overlay_running, Instant::now()),
            said: Vec::new(),
        }
    }

    fn pump(&mut self) {
        let Ok(current) = File::open(log::LOG_FILE) else {
            self.read_more();
            return;
        };
        let Some(file) = &self.file else {
            self.start(current, true);
            return;
        };
        let same = file_id(file).is_some() && file_id(file) == file_id(&current);
        self.read_more();
        if !same {
            self.mark("stata-overlay.log started again: the overlay was started again");
            self.start(current, false);
            return;
        }
        let read = (self.file.as_mut()).and_then(|file| file.stream_position().ok()).unwrap_or(0);
        if current.metadata().is_ok_and(|meta| meta.len() < read) {
            self.mark("stata-overlay.log was emptied");
            self.start(current, false);
        }
    }

    fn start(&mut self, mut file: File, at_end: bool) {
        self.pending.clear();
        let len = file.metadata().map_or(0, |meta| meta.len());
        if at_end && len > TAIL_BYTES && file.seek(SeekFrom::Start(len - TAIL_BYTES)).is_ok() {
            let mut reader = BufReader::new(&mut file);
            let mut skipped = Vec::new();
            let _ = reader.read_until(b'\n', &mut skipped);
            let at = len - TAIL_BYTES + skipped.len() as u64;
            drop(reader);
            let _ = file.seek(SeekFrom::Start(at));
        }
        self.file = Some(file);
        self.read_more();
    }

    fn read_more(&mut self) {
        let Some(file) = &mut self.file else {
            return;
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() || bytes.is_empty() {
            return;
        }
        self.pending.extend_from_slice(&bytes);
        let Some(end) = self.pending.iter().rposition(|&b| b == b'\n') else {
            return;
        };
        let complete: Vec<u8> = self.pending.drain(..=end).collect();
        for line in complete[..end].split(|&b| b == b'\n') {
            let line = String::from_utf8_lossy(line.strip_suffix(b"\r").unwrap_or(line)).into_owned();
            let timed = line.len() > 12
                && line.is_char_boundary(12)
                && line.as_bytes()[12] == b' '
                && line.as_bytes()[8] == b'.';
            let (time, text) = if timed {
                (line[..12].to_string(), line[13..].to_string())
            } else {
                (String::new(), line)
            };
            self.push(time, text, false);
        }
    }

    fn mark(&mut self, text: &str) {
        self.push(String::new(), format!("--- {text} ---"), true);
    }

    fn push(&mut self, time: String, text: String, mark: bool) {
        self.seq += 1;
        if self.lines.len() == KEPT {
            self.lines.pop_front();
        }
        self.lines.push_back(Line { seq: self.seq, time, text, mark });
    }

    fn since(&self, after: u64) -> Vec<Line> {
        let newer = self.lines.partition_point(|line| line.seq <= after);
        self.lines.range(newer..).cloned().collect()
    }

    fn new_title(&mut self) -> Option<String> {
        let (was, at) = self.overlay;
        if at.elapsed() < OVERLAY_EVERY {
            return None;
        }
        let running = overlay_running();
        self.overlay = (running, Instant::now());
        (running != was).then(|| title(running))
    }
}

fn file_id(file: &File) -> Option<(u32, u32, u32)> {
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) };
    (ok != 0).then_some((info.dwVolumeSerialNumber, info.nFileIndexHigh, info.nFileIndexLow))
}

#[derive(Serialize)]
struct Poll {
    lines: Vec<Line>,
    tab: Option<&'static str>,
}

#[tauri::command]
async fn log_lines(app: AppHandle, after: u64) -> Poll {
    let tab = tab_wanted().map(Tab::name);
    Poll { lines: new_lines(&app, after), tab }
}

fn new_lines(app: &AppHandle, after: u64) -> Vec<Line> {
    let tail = app.state::<Mutex<Tail>>();
    let (lines, title) = {
        let mut tail = lock(&tail);
        tail.pump();
        for line in std::mem::take(&mut tail.said) {
            tail.mark(&line);
        }
        (tail.since(after), tail.new_title())
    };
    if let Some(title) = title {
        set_title(app, &title);
    }
    lines
}

#[tauri::command]
fn open_log_file() {
    open_path(log::LOG_FILE);
}

#[tauri::command]
fn open_logs_folder() {
    open_folder(log::LOG_DIR);
}

#[derive(Serialize)]
struct SettingsPage {
    path: String,
    notes: Vec<String>,
    actions: Vec<ActionRow>,
    keys: Vec<KeyRow>,
    save_captures: bool,
    captures_kept: usize,
    realm: &'static str,
    realms: Vec<RealmRow>,
}

#[derive(Serialize)]
struct RealmRow {
    key: &'static str,
    label: &'static str,
}

#[derive(Serialize)]
struct KeyRow {
    vk: u16,
    name: &'static str,
    shown: String,
}

#[derive(Serialize)]
struct ActionRow {
    id: &'static str,
    name: &'static str,
    what: &'static str,
    binding: String,
    default: String,
}

fn settings_path() -> Result<PathBuf, String> {
    hotkeys::settings_path().ok_or_else(|| "no APPDATA folder to keep the settings in".to_string())
}

fn bindings_from(page: &HashMap<String, String>) -> (Bindings, Vec<Problem>) {
    let mut bindings = settings_path().map_or_else(|_| hotkeys::defaults(), |path| hotkeys::load(&path).0);
    let mut unreadable = Vec::new();
    for action in hotkeys::Action::ALL {
        if let Some(text) = page.get(action.id()) {
            match text.parse() {
                Ok(binding) => bindings[action as usize] = binding,
                Err(text) => unreadable.push(Problem { action: action.id(), blocks: true, text }),
            }
        }
    }
    (bindings, unreadable)
}

#[tauri::command]
fn settings_get() -> SettingsPage {
    let (path, (bindings, notes), save_captures, picked) = match settings_path() {
        Ok(path) => (
            path.display().to_string(),
            hotkeys::load(&path),
            captures::setting_at(&path),
            realm::setting_at(&path),
        ),
        Err(why) => (String::new(), (hotkeys::defaults(), vec![why]), true, Realm::default()),
    };
    let row = |action: hotkeys::Action| ActionRow {
        id: action.id(),
        name: action.name(),
        what: action.what(),
        binding: bindings[action as usize].to_string(),
        default: action.default_binding().to_string(),
    };
    let actions: Vec<_> = hotkeys::Action::ALL.into_iter().map(row).collect();
    let keys = hotkeys::by_vk().into_iter().map(|(vk, name, shown)| KeyRow { vk, name, shown }).collect();
    let realms = Realm::ALL.into_iter().map(|r| RealmRow { key: r.key(), label: r.label() }).collect();
    SettingsPage {
        path,
        notes,
        actions,
        keys,
        save_captures,
        captures_kept: captures::KEPT,
        realm: picked.key(),
        realms,
    }
}

#[tauri::command]
fn settings_realm(key: String) -> Result<(), String> {
    let picked = Realm::from_key(&key).ok_or_else(|| format!("no realm {key:?}"))?;
    realm::save_setting(&settings_path()?, picked)
}

#[tauri::command]
fn settings_captures(on: bool) -> Result<(), String> {
    captures::save_setting(&settings_path()?, on)
}

#[tauri::command]
fn settings_check(bindings: HashMap<String, String>) -> Vec<Problem> {
    let (bindings, mut problems) = bindings_from(&bindings);
    problems.extend(hotkeys::problems(&bindings));
    problems
}

#[tauri::command]
fn settings_save(bindings: HashMap<String, String>) -> Result<String, String> {
    let (bindings, unreadable) = bindings_from(&bindings);
    if let Some(problem) = unreadable.into_iter().next() {
        return Err(problem.text);
    }
    let path = settings_path()?;
    hotkeys::save(&path, &bindings)?;
    Ok(path.display().to_string())
}

pub fn open_path(relative: &str) {
    let path = std::env::current_dir().unwrap_or_default().join(relative);
    bazar_core::panel::open_in_browser(&path.to_string_lossy());
}

pub fn open_folder(relative: &str) {
    let path = std::env::current_dir().unwrap_or_default().join(relative);
    bazar_core::panel::open_folder(&path);
}
