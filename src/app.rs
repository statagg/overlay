use crate::panel::{
    Ask, Notifier, Overlay, PairingCode, Phase, SignIn, Unpaired, is_diablo_active,
};
use crate::pipeline::{self, D2Item};
use crate::{catalog, hotkeys, ocr, site};
use hotkeys::Action;
use ort::session::Session;
use std::cell::OnceCell;
use std::collections::HashMap;
use std::io::Write;
use std::panic::AssertUnwindSafe;
use std::pin::Pin;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::task::{Context, Poll};
use stata_client::{Revoked, Setup, Site, StataHandle, TokenSource};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TrySendError;
use windows_sys::Win32::Foundation::{
    CloseHandle, HANDLE, INVALID_HANDLE_VALUE, LPARAM, LRESULT, WPARAM,
};
use windows_sys::Win32::System::Console::GetConsoleProcessList;
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForMultipleObjects,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_SYSKEYDOWN, WM_SYSKEYUP,
};

const OCR_MODEL: &str = "ocr.onnx";

static HOTKEYS_PAUSED: AtomicBool = AtomicBool::new(false);

pub fn pause_hotkeys(paused: bool) {
    HOTKEYS_PAUSED.store(paused, Relaxed);
}

static BEFORE_EXIT: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

pub fn set_before_exit(before: fn()) {
    let _ = BEFORE_EXIT.set(before);
}

const PICKED_UP_LATE: Duration = Duration::from_millis(50);

enum AppAction {
    EvaluateItem(Instant),
}

pub fn start_with(notifier: Arc<dyn Notifier>) -> Result<Overlay, Box<dyn std::error::Error>> {
    exit_with_launcher();
    hotkeys::load_at_start();
    let redraw = notifier.clone();
    hotkeys::watch(move || redraw.changed());

    site::load();
    catalog::load();
    std::thread::spawn(crate::capture::prepare);

    let mut session = Session::builder()?.commit_from_file("tooltip.onnx")?;
    pipeline::warm_up(&mut session)?;
    println!("ONNX model loaded successfully.");
    let mut reader = ocr::LineReader::load(OCR_MODEL)?;
    reader.warm_up()?;
    println!("OCR model {} loaded.", OCR_MODEL);

    let setup = {
        let keys = site_keys(std::path::Path::new(".env"));
        stata_client::Setup::from_values(move |name| match name {
            "STATA_URL" => keys.url.clone(),
            "STATA_TOKEN" => keys.token.clone(),
            _ => None,
        })
    };
    let site_url = match &setup {
        Ok(Setup::Ready(config, _)) => Some(config.url.clone()),
        Ok(Setup::Pair(site)) => Some(site.url.clone()),
        Err(_) => None,
    };
    let (stata, paired) = match setup {
        Ok(Setup::Ready(config, source)) => {
            let site = config.site();
            let token = config.token.clone();
            match start_stata(config, source == TokenSource::Paired) {
                Ok(handle) if source == TokenSource::Paired => (None, Some((site, Some((handle, token))))),
                Ok(handle) => (Some(handle), None),
                Err(e) => {
                    println!("[Stata] List off: {}", e);
                    (None, None)
                }
            }
        }
        Ok(Setup::Pair(site)) => (None, Some((site, None))),
        Err(e) => {
            println!("[Stata] List off: {}", e);
            (None, None)
        }
    };
    let overlay = Overlay::new(stata, site_url, notifier);
    if let Some((site, started)) = paired {
        keep_paired(overlay.clone(), site, started);
    }
    let (tx, rx) = mpsc::channel::<AppAction>(2);

    let hook = HotkeyHook::new(HookTarget { overlay: overlay.clone(), tx });
    std::thread::spawn(move || {
        if let Err(error) = run_keyboard_hook(move |vk, down| hook.key(vk, down)) {
            eprintln!("Error listening for events: {}", error);
        }
    });

    println!("Stata.gg Overlay started!");
    println!(
        " - {} while hovering over an item in D2R: evaluate it (shown next to the tooltip).",
        hotkeys::label(Action::Evaluate)
    );
    println!(
        " - The pin button on the result panel: scroll it with the mouse. {}: hide it.",
        hotkeys::label(Action::Close)
    );
    if overlay.can_list() {
        println!(" - The List button on the result panel: send the item to stata.gg.");
    }
    println!(
        " - The keys are changed in the tray menu's Settings..., kept in %APPDATA%\\Stata.gg Overlay\\settings.json."
    );

    let worker_overlay = overlay.clone();
    std::thread::spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(rt) => rt,
            Err(e) => {
                eprintln!("Failed to start async runtime: {}", e);
                return;
            }
        };
        runtime.block_on(worker(rx, worker_overlay, session, reader));
        eprintln!(
            "The worker has stopped: {} does nothing until the overlay is restarted.",
            hotkeys::label(Action::Evaluate)
        );
    });
    Ok(overlay)
}

thread_local! {
    static ON_KEY: OnceCell<Box<dyn Fn(u32, bool) -> bool>> = const { OnceCell::new() };
}

fn run_keyboard_hook(on_key: impl Fn(u32, bool) -> bool + 'static) -> std::io::Result<()> {
    ON_KEY.with(|cell| {
        let _ = cell.set(Box::new(on_key));
    });
    let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), null_mut(), 0) };
    if hook.is_null() {
        return Err(std::io::Error::last_os_error());
    }
    let mut message: MSG = unsafe { std::mem::zeroed() };
    while unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } > 0 {}
    unsafe { UnhookWindowsHookEx(hook) };
    Ok(())
}

unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let down = match wparam as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => Some(true),
            WM_KEYUP | WM_SYSKEYUP => Some(false),
            _ => None,
        };
        if let Some(down) = down {
            let vk = unsafe { (*(lparam as *const KBDLLHOOKSTRUCT)).vkCode };
            if ON_KEY.with(|on_key| on_key.get().is_some_and(|on_key| on_key(vk, down))) {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

trait HotkeyTarget {
    fn paused(&self) -> bool;
    fn modifiers(&self) -> u8;
    fn diablo_active(&self) -> bool;
    fn dismiss_toast(&self) -> bool;
    fn hide_shown(&self) -> bool;
    fn hide(&self);
    fn act(&self, action: Action);
}

struct HookTarget {
    overlay: Overlay,
    tx: mpsc::Sender<AppAction>,
}

impl HookTarget {
    fn send(&self, action: AppAction) {
        match self.tx.try_send(action) {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                eprintln!("Still busy with the previous item, keypress ignored.")
            }
            Err(TrySendError::Closed(_)) => {
                eprintln!("The worker has stopped, keypress ignored: restart the overlay.")
            }
        }
    }
}

impl HotkeyTarget for HookTarget {
    fn paused(&self) -> bool {
        HOTKEYS_PAUSED.load(Relaxed)
    }

    fn modifiers(&self) -> u8 {
        hotkeys::modifiers_now()
    }

    fn diablo_active(&self) -> bool {
        is_diablo_active()
    }

    fn dismiss_toast(&self) -> bool {
        self.overlay.dismiss_toast()
    }

    fn hide_shown(&self) -> bool {
        self.overlay.hide_shown()
    }

    fn hide(&self) {
        self.overlay.hide()
    }

    fn act(&self, action: Action) {
        match action {
            Action::Evaluate => self.send(AppAction::EvaluateItem(Instant::now())),
            Action::Close => {}
        }
    }
}

struct HotkeyHook<T> {
    target: T,
    held: [AtomicU32; hotkeys::COUNT],
}

impl<T: HotkeyTarget> HotkeyHook<T> {
    fn new(target: T) -> Self {
        HotkeyHook { target, held: [const { AtomicU32::new(0) }; hotkeys::COUNT] }
    }

    fn key(&self, vk: u32, down: bool) -> bool {
        if self.target.paused() {
            return false;
        }
        let code = hotkeys::code_of_vk(vk);
        if code == 0 {
            return false;
        }
        let held = &self.held;
        if !down {
            return held.iter().any(|held| held.compare_exchange(code, 0, Relaxed, Relaxed).is_ok());
        }
        if held.iter().any(|held| held.load(Relaxed) == code) {
            return true;
        }
        match hotkeys::pressed(code, self.target.modifiers()) {
            Some(Action::Close) => {
                if self.target.diablo_active()
                    && (self.target.dismiss_toast() || self.target.hide_shown())
                {
                    held[Action::Close as usize].store(code, Relaxed);
                    return true;
                }
                if !self.target.dismiss_toast() {
                    self.target.hide();
                }
            }
            Some(Action::Evaluate) if self.target.diablo_active() => {
                held[Action::Evaluate as usize].store(code, Relaxed);
                self.target.act(Action::Evaluate);
                return true;
            }
            _ => {}
        }
        false
    }
}

const QUEUE_DIR: &str = "stata-queue";

fn start_stata(config: stata_client::Config, paired: bool) -> Result<StataHandle, String> {
    stata_client::StataClient::new(config, QUEUE_DIR)
        .map(|mut client| {
            if paired {
                client = client.paired();
            }
            client
        })
        .and_then(|client| client.start().map_err(|e| e.to_string()))
}

fn keep_paired(overlay: Overlay, site: Site, started: Option<(StataHandle, String)>) {
    let mut token = started.as_ref().map(|(_, token)| token.clone());
    let mut ended = started.map(|(handle, _)| watch(&overlay, handle));
    let run = move || {
        let runtime = match tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            Ok(runtime) => runtime,
            Err(e) => return println!("[Stata] Pairing off: {e}"),
        };
        loop {
            let ends = match ended.take() {
                Some(ends) => ends,
                None => {
                    let paired = runtime.block_on(pair(&overlay, &site));
                    if let Err(e) = stata_client::store::save(&site.url, &paired) {
                        println!("[Stata] Paired token not kept, pairing again next start: {e}");
                    }
                    token = Some(paired.clone());
                    match start_stata(site.with_token(paired), true) {
                        Ok(handle) => {
                            println!("[Stata] Paired: List on");
                            watch(&overlay, handle)
                        }
                        Err(e) => {
                            overlay.set_sign_in(None);
                            return println!("[Stata] List off: {e}");
                        }
                    }
                }
            };
            let Ok(why) = ends.recv() else { return };
            stata_client::store::delete();
            overlay.set_unpair(None);
            let deleted = end_client(why, overlay.set_stata(None), QUEUE_DIR);
            match why {
                Unpaired::Refused => {
                    println!("[Stata] stata.gg refused the paired token: pairing again")
                }
                Unpaired::Removed => {
                    match deleted {
                        Ok(0) => {}
                        Ok(1) => println!("[Stata] Pairing removed: 1 waiting listing deleted"),
                        Ok(n) => println!("[Stata] Pairing removed: {n} waiting listings deleted"),
                        Err(e) => println!("[Stata] Pairing removed, waiting listings not deleted: {e}"),
                    }
                    overlay.waiting_deleted();
                    let revoke = |token| runtime.block_on(stata_client::revoke(&site.with_token(token)));
                    match token.take().map(revoke) {
                        Some(Revoked::Ended) => {
                            println!("[Stata] Pairing removed, and ended on the site: pairing again")
                        }
                        Some(Revoked::NotTold(why)) => println!(
                            "[Stata] Pairing removed on this PC, but the site was not told ({}): remove this \
                             overlay on stata.gg. Pairing again",
                            stata_client::printable(&why)
                        ),
                        None => println!("[Stata] Pairing removed: pairing again"),
                    }
                }
            }
        }
    };
    if let Err(e) = std::thread::Builder::new().name("stata-link".into()).spawn(run) {
        println!("[Stata] Pairing off: {e}");
    }
}

fn end_client(why: Unpaired, client: Option<StataHandle>, queue_dir: &str) -> std::io::Result<usize> {
    if let Some(client) = client {
        client.stop();
    }
    match why {
        Unpaired::Refused => Ok(0),
        Unpaired::Removed => stata_client::clear_queue(queue_dir),
    }
}

fn watch(overlay: &Overlay, handle: StataHandle) -> std::sync::mpsc::Receiver<Unpaired> {
    let (unpaired, ends) = std::sync::mpsc::channel();
    let refused = unpaired.clone();
    handle.on_unauthorized(move || {
        let _ = refused.send(Unpaired::Refused);
    });
    overlay.set_stata(Some(handle));
    overlay.set_unpair(Some(unpaired));
    ends
}

async fn pair(overlay: &Overlay, site: &Site) -> String {
    let pairing = match stata_client::pairing::Pairing::new(site.clone()) {
        Ok(pairing) => pairing,
        Err(e) => {
            println!("[Stata] Pairing off: {e}");
            return std::future::pending().await;
        }
    };
    let mut presses = overlay.sign_in_presses();
    overlay.set_sign_in(Some(SignIn::default()));
    let url = site.pair_url();
    loop {
        if presses.recv().await.is_none() {
            return std::future::pending().await;
        }
        let issued = pairing.issue().await;
        while presses.try_recv().is_ok() {}
        let code = match issued {
            Ok(code) => code,
            Err(why) => {
                println!("[Stata] Pairing: no code ({})", stata_client::printable(&why));
                overlay.set_sign_in(Some(SignIn {
                    issue: Ask::Failed(why),
                    ..SignIn::default()
                }));
                continue;
            }
        };
        let expires = chrono::DateTime::parse_from_rfc3339(&code.expires_at)
            .map(|at| at.with_timezone(&chrono::Local).format("%H:%M").to_string())
            .unwrap_or_default();
        let shown = PairingCode {
            code: code.code.clone(),
            url: url.clone(),
            expires,
        };
        println!(
            "[Stata] Pairing: a code was issued, expires {} (shown on the panel)",
            if shown.expires.is_empty() { "in 10 minutes" } else { &shown.expires }
        );
        overlay.set_sign_in(Some(SignIn {
            code: Some(shown),
            ..SignIn::default()
        }));
        overlay.open_pairing_page();
        let ended = match pairing.wait_for_approval(&code).await {
            Ok(token) => return token,
            Err(ended) => ended,
        };
        match &ended {
            stata_client::pairing::Ended::Expired => {
                println!("[Stata] Pairing code expired: press Sign in for a new one")
            }
            stata_client::pairing::Ended::Stopped(why) => println!(
                "[Stata] Pairing code stopped working ({}): press Sign in for a new one",
                stata_client::printable(why)
            ),
        }
        while presses.try_recv().is_ok() {}
        overlay.set_sign_in(Some(SignIn {
            ended: Some(ended),
            ..SignIn::default()
        }));
    }
}

fn exit_with_launcher() {
    std::thread::spawn(|| {
        let launchers = unsafe { launcher_processes() };
        if launchers.is_empty() {
            return;
        }
        unsafe { WaitForMultipleObjects(launchers.len() as u32, launchers.as_ptr(), 0, INFINITE) };
        let _ = writeln!(
            std::io::stdout(),
            "The terminal that started the overlay is gone, exiting."
        );
        if let Some(before) = BEFORE_EXIT.get() {
            before();
        }
        std::process::exit(0);
    });
}

unsafe fn launcher_processes() -> Vec<HANDLE> {
    unsafe {
        let mut on_console = [0u32; 64];
        let count = GetConsoleProcessList(on_console.as_mut_ptr(), on_console.len() as u32);
        let Some(on_console) = on_console.get(..count as usize) else {
            return Vec::new();
        };

        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return Vec::new();
        }
        let mut parents = HashMap::new();
        let mut entry = PROCESSENTRY32W {
            dwSize: size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry);
        while more != 0 {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);

        let mut handles = Vec::new();
        let mut pid = GetCurrentProcessId();
        while let Some(&parent) = parents.get(&pid)
            && on_console.contains(&parent)
            && handles.len() < on_console.len()
        {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, parent);
            if !handle.is_null() {
                handles.push(handle);
            }
            pid = parent;
        }
        handles
    }
}

async fn worker(
    mut rx: mpsc::Receiver<AppAction>,
    overlay: Overlay,
    mut session: Session,
    mut reader: ocr::LineReader,
) {
    let mut next = rx.recv().await;
    while let Some(action) = next.take() {
        if !is_diablo_active() {
            println!("Diablo II: Resurrected window is not active. Skipping...");
            next = rx.recv().await;
            continue;
        }

        match action {
            AppAction::EvaluateItem(pressed) => {
                let ended_by = {
                    let evaluation = std::pin::pin!(evaluate(
                        &overlay,
                        &mut session,
                        &mut reader,
                        pressed,
                    ));
                    let mut evaluation = CatchPanic::new(evaluation);
                    tokio::select! {
                        outcome = &mut evaluation => {
                            if outcome.is_err() {
                                evaluation_panicked(&overlay);
                            }
                            None
                        }
                        pressed = rx.recv() => match pressed {
                            Some(AppAction::EvaluateItem(at)) => {
                                println!(
                                    "New {}, the previous evaluation is dropped.",
                                    hotkeys::label(Action::Evaluate)
                                );
                                Some(Some(AppAction::EvaluateItem(at)))
                            }
                            None => Some(None),
                        },
                    }
                };
                next = match ended_by {
                    Some(next) => next,
                    None => rx.recv().await,
                };
            }
        }
    }
}

struct CatchPanic<F>(Option<F>);

impl<F: Future + Unpin> CatchPanic<F> {
    fn new(future: F) -> Self {
        CatchPanic(Some(future))
    }
}

impl<F: Future + Unpin> Future for CatchPanic<F> {
    type Output = Result<F::Output, ()>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(future) = self.0.as_mut() else {
            return Poll::Ready(Err(()));
        };
        match std::panic::catch_unwind(AssertUnwindSafe(|| Pin::new(future).poll(cx))) {
            Ok(Poll::Pending) => Poll::Pending,
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Err(_) => {
                self.0 = None;
                Poll::Ready(Err(()))
            }
        }
    }
}

fn evaluation_panicked(overlay: &Overlay) {
    eprintln!("The evaluation panicked; the worker goes on with the next press.");
    overlay.fail_running("Evaluation failed, see the log");
}

async fn evaluate(
    overlay: &Overlay,
    session: &mut Session,
    reader: &mut ocr::LineReader,
    pressed: Instant,
) {
    println!(
        "Hotkey {} pressed! Evaluating item value...",
        hotkeys::label(Action::Evaluate)
    );
    let waited = pressed.elapsed();
    if waited > PICKED_UP_LATE {
        println!(
            "{} picked up {} ms after the key.",
            hotkeys::label(Action::Evaluate),
            waited.as_millis()
        );
    }
    let generation = overlay.begin();
    let ask = |item: stata_client::PriceItem, socketed: Option<Vec<String>>| {
        overlay.ask_price(generation, item.clone());
        overlay.ask_market(generation, item, socketed);
    };
    let ask_currency = || {
        overlay.ask_runes(false);
        overlay.ask_currencies();
    };
    let ask_market = |item: stata_client::PriceItem, socketed: Option<Vec<String>>| {
        overlay.ask_market(generation, item, socketed);
    };
    overlay.wait_until_hidden().await;
    let result = pipeline::capture_and_parse(
        &ask,
        &ask_currency,
        &ask_market,
        session,
        reader,
        || {
            overlay.update(generation, Phase::Working { anchor: None });
            println!(
                "Screen captured {} ms after {}, loading panel shown",
                pressed.elapsed().as_millis(),
                hotkeys::label(Action::Evaluate)
            );
        },
        |bbox| overlay.update(generation, Phase::Working { anchor: Some(bbox) }),
        |capture| overlay.set_capture(generation, capture),
    )
    .await;
    match result {
        Ok(pipeline::Captured::Item(anchor, item)) => {
            print_item(&item);
            overlay.report_if_flagged(generation, &item);
            overlay.update(generation, Phase::Done { anchor, item });
        }
        Ok(pipeline::Captured::Nothing) => {
            println!("No tooltip detected, showing the wiki.");
            overlay.update(generation, Phase::Wiki);
        }
        Err(e) => {
            eprintln!("Error: {}", e);
            overlay.update(
                generation,
                Phase::Failed {
                    message: format!("Error: {}", e),
                },
            );
        }
    }
}

fn print_item(item: &D2Item) {
    println!("\n--- {} ---", item.name);
    println!("Rarity: {}", item.rarity);
    if let Some(base) = &item.base_item {
        println!("Base: {}", base);
    }
    if let Some(lvl) = item.required_level {
        println!("Required level: {}", lvl);
    }
    if let Some(def) = item.defense {
        println!("Defense: {}", def);
    }
    if let Some(dmg) = &item.damage {
        println!("Damage: {}", dmg);
    }
    if let Some(speed) = &item.speed {
        println!("Speed: {}", speed);
    }

    println!("\nSTATS:");
    for (i, stat) in item.stats.iter().enumerate() {
        match item.rolls.get(i).copied().flatten().filter(|r| !r.fixed()) {
            Some(roll) => {
                let range = catalog::range_text(roll.min, roll.max);
                match roll.higher_tier() {
                    Some(best) => println!(
                        " - {} ({}, best {} {})",
                        stat,
                        range,
                        catalog::range_text(best.min, best.max),
                        best.affix
                    ),
                    None if roll.top_tier() => println!(
                        " - {} ({}, top tier {})",
                        stat,
                        range,
                        roll.best.map_or("", |b| b.rolled_as)
                    ),
                    None => println!(" - {} ({})", stat, range),
                }
            }
            None => println!(" - {}", stat),
        }
    }
    println!("-------------------------------------------\n");
}

fn site_keys(path: &std::path::Path) -> SiteKeys {
    site_keys_with(path, process_env)
}

fn process_env(name: &str) -> Option<String> {
    match std::env::var(name) {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => Some(String::new()),
    }
}

struct SiteKeys {
    url: Option<String>,
    token: Option<String>,
}

const ENV_MAX: u64 = 64 * 1024;

fn site_keys_with(path: &std::path::Path, env: impl Fn(&str) -> Option<String>) -> SiteKeys {
    let file = match crate::read_capped_text(path, ENV_MAX) {
        Ok(text) => parse_site_keys(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => SiteKeys { url: None, token: None },
        Err(e) => {
            println!("[Stata] {} unreadable ({e})", path.display());
            SiteKeys { url: None, token: None }
        }
    };
    SiteKeys {
        url: env("STATA_URL").or(file.url),
        token: env("STATA_TOKEN").or(file.token),
    }
}

fn parse_site_keys(text: &str) -> SiteKeys {
    let mut keys = SiteKeys { url: None, token: None };
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    for line in text.split('\n') {
        let Some((key, value)) = site_line(line) else { continue };
        match key {
            "STATA_URL" => keys.url = Some(value),
            "STATA_TOKEN" => keys.token = Some(value),
            _ => {}
        }
    }
    keys
}

fn site_line(line: &str) -> Option<(&str, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let line = match line.strip_prefix("export") {
        Some(rest) if rest.starts_with(|c: char| c.is_whitespace()) => rest.trim_start(),
        _ => line,
    };
    let (key, value) = line.split_once('=')?;
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    Some((key, unquote(value.trim()).to_string()))
}

fn unquote(value: &str) -> &str {
    let bytes = value.as_bytes();
    if bytes.len() >= 2 {
        let quote = bytes[0];
        if (quote == b'"' || quote == b'\'') && bytes[bytes.len() - 1] == quote {
            return &value[1..value.len() - 1];
        }
    }
    value
}
