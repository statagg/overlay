pub mod view;

use crate::pipeline::{Bbox, Capture, D2Item};
use crate::market_api::{self, MarketSlot};
use crate::price_api::{self, PriceSlot};
use crate::currency_list::CurrencyLists;
use crate::rune_list::RuneLists;
use crate::px_rect::PxRect;
use crate::stata;
use crate::wiki;
use serde::{Deserialize, Serialize};
use stata_client::{Outcome, Refusal, Report, ReportKind, Reported, StataHandle, Trigger, TzAlert};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetCursorPos, GetForegroundWindow, InternalGetWindowText,
};

pub const SETTINGS_FILE: &str = "overlay_settings.json";
const SETTINGS_MAX: u64 = 1024 * 1024;
const TOOLTIP_GAP: f32 = 12.0;
const CURSOR_WIDTH: u32 = 32;
pub const MESSAGE_TIMEOUT: Duration = Duration::from_secs(4);
pub const TOAST_TIME: Duration = Duration::from_secs(10);
const TZ_SHOWN_FILE: &str = "tz-shown.json";
const TZ_SHOWN_KEPT: usize = 50;
const TZ_SHOWN_MAX: u64 = 64 * 1024;
const HIDE_TIMEOUT: Duration = Duration::from_millis(300);
const COMPOSITOR_DELAY: Duration = Duration::from_millis(40);

pub fn is_diablo_active() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut buffer: [u16; 512] = [0; 512];
        let len = InternalGetWindowText(hwnd, buffer.as_mut_ptr(), buffer.len() as i32);
        if len == 0 {
            return false;
        }
        String::from_utf16_lossy(&buffer[..len as usize]) == "Diablo II: Resurrected"
            && is_game_process(hwnd)
    }
}

fn is_game_process(hwnd: windows_sys::Win32::Foundation::HWND) -> bool {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
    unsafe {
        let mut pid = 0u32;
        if GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
            return false;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return false;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        is_game_exe(&path)
    }
}

fn is_game_exe(path: &str) -> bool {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    name.eq_ignore_ascii_case("D2R.exe")
}

#[derive(Clone)]
pub enum Phase {
    Hidden,
    Capturing,
    Working { anchor: Option<Bbox> },
    Done { anchor: Bbox, item: Box<D2Item> },
    Wiki,
    Failed { message: String },
}

pub struct State {
    pub phase: Phase,
    pub since: Instant,
    pub interactive: bool,
    pub generation: u64,
    pub window_visible: bool,
    pub hidden_at: Instant,
    pub cursor: Option<(i32, i32)>,
    pub buttons_px: Option<PxRect>,
    pub wiki_px: Option<PxRect>,
    pub picker_px: Option<PxRect>,
    pub folds_px: Vec<PxRect>,
    pub listing: Option<ListSlot>,
    pub sign_in: Option<SignIn>,
    pub paired: bool,
    pub web_login: Ask,
    pub toast: Option<Toast>,
    pub tz_alerts: Vec<TzAlert>,
    pub price: Option<PriceSlot>,
    pub answers: price_api::Answers,
    pub market: Option<MarketSlot>,
    pub markets: market_api::Markets,
    pub rune_lists: RuneLists,
    pub currency_lists: CurrencyLists,
}

#[derive(Clone, Debug)]
pub struct Toast {
    pub alert: TzAlert,
    pub since: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TzToasts {
    pub notify: bool,
    pub favs_only: bool,
}

impl TzToasts {
    fn toasts(self, alert: &TzAlert) -> bool {
        self.notify && (alert.starred || !self.favs_only)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SignIn {
    pub code: Option<PairingCode>,
    pub issue: Ask,
    pub ended: Option<stata_client::pairing::Ended>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SignInPress {
    Open(String),
    Ask,
    Nothing,
}

impl SignIn {
    pub fn press(&mut self) -> SignInPress {
        if let Some(code) = &self.code {
            return SignInPress::Open(code.link());
        }
        if self.issue.busy() {
            return SignInPress::Nothing;
        }
        self.issue = Ask::Busy;
        self.ended = None;
        SignInPress::Ask
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairingCode {
    pub code: String,
    pub url: String,
    pub expires: String,
}

impl PairingCode {
    pub fn link(&self) -> String {
        format!("{}?code={}", self.url, query_encoded(&self.code))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unpaired {
    Refused,
    Removed,
}

fn open_pairing_link(url: &str) {
    println!("[Stata] Opening the pairing page");
    open_in_browser(url);
}

pub fn open_in_browser(url: &str) {
    shell_execute("open", url, "[Stata] Browser");
}

pub fn open_folder(folder: &std::path::Path) {
    if !folder.is_dir() {
        return println!("[Overlay] Folder not opened: {} isn't a folder", folder.display());
    }
    shell_execute("explore", &folder.to_string_lossy(), "[Overlay] Folder");
}

fn shell_execute(verb: &'static str, target: &str, what: &'static str) {
    let url = target.to_string();
    let spawned = std::thread::Builder::new()
        .name("open-url".into())
        .spawn(move || {
            use windows_sys::Win32::System::Com::{
                COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
            };
            use windows_sys::Win32::UI::Shell::ShellExecuteW;
            use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
            let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
            let (verb, file) = (wide(verb), wide(&url));
            let done = unsafe {
                let com = CoInitializeEx(
                    std::ptr::null(),
                    (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
                );
                let done = ShellExecuteW(
                    std::ptr::null_mut(),
                    verb.as_ptr(),
                    file.as_ptr(),
                    std::ptr::null(),
                    std::ptr::null(),
                    SW_SHOWNORMAL,
                );
                if com >= 0 {
                    CoUninitialize();
                }
                done as usize
            };
            if done <= 32 {
                println!("{what} not opened: ShellExecute error {done}");
            }
        });
    if let Err(e) = spawned {
        println!("{what} not opened: {e}");
    }
}

fn query_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub struct ListSlot {
    pub generation: u64,
    pub capture: Arc<Capture>,
    pub listing: Option<stata_client::Listing>,
    pub status: ListStatus,
    pub report: Reporting,
}

#[derive(Default)]
pub struct Reporting {
    pub ocr_input: Option<Arc<Vec<u8>>>,
    pub dialog: bool,
    pub note: String,
    pub status: ReportStatus,
    pub auto: bool,
}

#[derive(Clone, Default)]
pub enum ReportStatus {
    #[default]
    Unsent,
    Sending,
    Done(Reported),
}

impl ReportStatus {
    pub fn text(&self) -> Option<(String, Tone)> {
        match self {
            ReportStatus::Unsent => None,
            ReportStatus::Sending => Some(("Sending the report…".to_string(), Tone::Muted)),
            ReportStatus::Done(reported) => Some((
                reported.panel_text(),
                match reported {
                    Reported::Sent { .. } => Tone::Good,
                    Reported::Kept { .. } | Reported::AfterPairing | Reported::DailyLimit => Tone::Gold,
                    Reported::Refused { .. } | Reported::Failed(_) => Tone::Error,
                },
            )),
        }
    }
}

impl Reporting {
    pub fn can_send(&self) -> bool {
        self.ocr_input.is_some()
            && !matches!(self.status, ReportStatus::Sending | ReportStatus::Done(Reported::Sent { .. }))
    }
}

#[derive(Clone)]
pub enum ListStatus {
    Unsent,
    Sending,
    Done(Outcome),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Muted,
    Gold,
    Good,
    Error,
}

impl ListStatus {
    pub fn text(&self) -> Option<(String, Tone)> {
        match self {
            ListStatus::Unsent => None,
            ListStatus::Sending => Some(("Sending…".to_string(), Tone::Muted)),
            ListStatus::Done(outcome) => Some((
                outcome.panel_text(),
                match outcome {
                    Outcome::Sent { .. } => Tone::Good,
                    Outcome::Queued { .. } | Outcome::AfterPairing => Tone::Gold,
                    Outcome::Refused { .. } | Outcome::Failed(_) => Tone::Error,
                },
            )),
        }
    }

    pub fn can_send(&self) -> bool {
        !matches!(
            self,
            ListStatus::Sending | ListStatus::Done(Outcome::Sent { .. })
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Ask {
    #[default]
    Idle,
    Busy,
    Failed(String),
}

impl Ask {
    pub fn busy(&self) -> bool {
        *self == Ask::Busy
    }
}

impl ListSlot {
    fn waits_on(&self, key: &str) -> bool {
        self.listing.as_ref().is_some_and(|l| l.key == key) && self.status.waits()
    }

    fn waiting_deleted(&mut self) {
        let deleted = || ListStatus::Done(Outcome::Failed("removed with the pairing".into()));
        if self.status.waits() {
            self.status = deleted();
        }
    }

    fn report(&self, kind: ReportKind, trigger: Trigger, item: &stata_client::Item) -> Report {
        let mut report = Report::new(kind, trigger, item);
        if let ListStatus::Done(outcome) = &self.status {
            report.refusal = Refusal::of(outcome);
            if let Outcome::Sent { id, .. } = outcome {
                report.listing_id = Some(id.clone());
            }
        }
        report
    }

    fn auto_refused(&mut self) -> Option<(Report, Arc<Capture>, Arc<Vec<u8>>)> {
        let refused = matches!(self.status, ListStatus::Done(Outcome::Refused { status: 422, .. }));
        if !refused || self.report.auto {
            return None;
        }
        let item = &self.listing.as_ref()?.item;
        let jpeg = self.report.ocr_input.clone()?;
        self.report.auto = true;
        Some((self.report(ReportKind::Refused, Trigger::Auto, item), self.capture.clone(), jpeg))
    }
}

fn list_item(capture: &Capture, shown: &D2Item) -> stata_client::Item {
    let item = stata::item(capture, shown, crate::realm::current());
    item
}

fn send_read_report(
    stata: &StataHandle,
    state: &Arc<Mutex<State>>,
    notifier: &Arc<dyn Notifier>,
    (generation, user): (u64, bool),
    (report, capture, jpeg): (Report, Arc<Capture>, Arc<Vec<u8>>),
) {
    println!("[Stata] Report of the read ({:?}, {:?})", report.kind, report.trigger);
    let build = move || stata::read_report(report, &capture, &jpeg);
    let (state, notifier) = (state.clone(), notifier.clone());
    stata.report(build, move |reported| {
        if !user {
            return;
        }
        let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(slot) = s.list_slot(generation) {
            slot.report.status = ReportStatus::Done(reported);
            drop(s);
            notifier.changed();
        }
    });
}

impl ListStatus {
    fn waits(&self) -> bool {
        matches!(
            self,
            ListStatus::Done(Outcome::Queued { .. } | Outcome::AfterPairing)
        )
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

impl State {
    pub fn new() -> State {
        State {
            phase: Phase::Hidden,
            since: Instant::now(),
            interactive: false,
            generation: 0,
            window_visible: true,
            hidden_at: Instant::now(),
            cursor: None,
            buttons_px: None,
            wiki_px: None,
            picker_px: None,
            folds_px: Vec::new(),
            listing: None,
            sign_in: None,
            paired: false,
            web_login: Ask::Idle,
            toast: None,
            tz_alerts: Vec::new(),
            price: None,
            answers: price_api::Answers::default(),
            market: None,
            markets: market_api::Markets::default(),
            rune_lists: RuneLists::default(),
            currency_lists: CurrencyLists::default(),
        }
    }

    pub fn price(&self) -> Option<&PriceSlot> {
        self.price.as_ref().filter(|slot| slot.generation == self.generation)
    }

    pub fn market(&self) -> Option<&MarketSlot> {
        self.market.as_ref().filter(|slot| slot.generation == self.generation)
    }

    fn market_body(&self, generation: u64) -> Option<String> {
        (self.market.as_ref())
            .filter(|slot| slot.generation == generation)
            .map(|slot| slot.body.clone())
    }

    fn listed(&mut self, outcome: &Outcome, market: Option<&str>) {
        if let (Outcome::Sent { .. }, Some(body)) = (outcome, market) {
            self.markets.forget(body);
        }
    }

    pub fn toast(&self) -> Option<&Toast> {
        (self.toast.as_ref()).filter(|toast| toast.since.elapsed() < TOAST_TIME)
    }

    pub fn next_tz(&self, now: chrono::DateTime<chrono::Utc>) -> Option<&TzAlert> {
        (self.tz_alerts.iter())
            .filter(|alert| alert.starts_at > now)
            .min_by_key(|alert| alert.starts_at)
    }

    pub fn next_tz_left(&self, now: chrono::DateTime<chrono::Utc>) -> Option<Duration> {
        let next = self.next_tz(now)?;
        let left = (next.starts_at - now).to_std().ok()?;
        Some(left + Duration::from_secs(1))
    }

    pub fn toast_left(&mut self) -> Option<Duration> {
        let left = (self.toast.as_ref()).and_then(|toast| TOAST_TIME.checked_sub(toast.since.elapsed()));
        if left.is_none() {
            self.toast = None;
        }
        left
    }

    fn list_slot(&mut self, generation: u64) -> Option<&mut ListSlot> {
        self.listing
            .as_mut()
            .filter(|slot| slot.generation == generation)
    }

    pub fn cursor_over_buttons(&self) -> bool {
        cursor_over(self.buttons_px)
            || cursor_over(self.wiki_px)
            || cursor_over(self.picker_px)
            || self.folds_px.iter().any(|&rect| cursor_over(Some(rect)))
    }

    pub fn wants_window_on_top(&self, on_top: bool) -> bool {
        self.toast_up() || self.panel_shows(on_top, is_diablo_active)
    }

    pub fn toast_alone(&self, on_top: bool, diablo_active: bool) -> bool {
        self.toast_up() && !self.panel_shows(on_top, || diablo_active)
    }

    fn toast_up(&self) -> bool {
        self.toast().is_some() && !matches!(self.phase, Phase::Capturing)
    }

    fn panel_shows(&self, on_top: bool, diablo_active: impl FnOnce() -> bool) -> bool {
        !matches!(self.phase, Phase::Hidden | Phase::Capturing) && (on_top || diablo_active())
    }
}

pub trait Notifier: Send + Sync {
    fn changed(&self);
    fn changed_after(&self, after: Duration);
}

#[derive(Clone)]
pub struct Overlay {
    pub state: Arc<Mutex<State>>,
    notifier: Arc<dyn Notifier>,
    tz_toasts: Arc<Mutex<TzToasts>>,
    auto_reports: Arc<AtomicBool>,
    stata: Arc<Mutex<Option<StataHandle>>>,
    sign_in_press: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<()>>>>,
    unpair: Arc<Mutex<Option<std::sync::mpsc::Sender<Unpaired>>>>,
    site: Option<Arc<str>>,
}

impl Overlay {
    pub fn new(stata: Option<StataHandle>, site: Option<String>, notifier: Arc<dyn Notifier>) -> Self {
        let settings = Settings::load();
        let overlay = Self {
            stata: Arc::default(),
            sign_in_press: Arc::default(),
            unpair: Arc::default(),
            tz_toasts: Arc::new(Mutex::new(TzToasts {
                notify: settings.tz_notify,
                favs_only: settings.tz_favs_only,
            })),
            auto_reports: Arc::new(AtomicBool::new(settings.auto_reports)),
            state: Arc::new(Mutex::new(State::new())),
            notifier,
            site: site.map(Arc::from),
        };
        overlay.set_stata(stata);
        overlay
    }

    pub fn set_stata(&self, stata: Option<StataHandle>) -> Option<StataHandle> {
        if let Some(stata) = &stata {
            let (state, notifier) = (self.state.clone(), self.notifier.clone());
            let (client, auto) = (Arc::downgrade(&self.stata), self.auto_reports.clone());
            stata.on_retried(move |key, outcome| {
                let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(slot) = s.listing.as_mut().filter(|slot| slot.waits_on(key)) {
                    slot.status = ListStatus::Done(outcome.clone());
                    let generation = slot.generation;
                    let refused = auto.load(Relaxed).then(|| slot.auto_refused()).flatten();
                    let market = s.market_body(generation);
                    s.listed(outcome, market.as_deref());
                    drop(s);
                    notifier.changed();
                    let client = client.upgrade().and_then(|client| client.lock().unwrap_or_else(|e| e.into_inner()).clone());
                    if let (Some(refused), Some(client)) = (refused, client) {
                        send_read_report(&client, &state, &notifier, (generation, false), refused);
                    }
                }
            });
            watch_tz_alerts(stata, &self.state, &self.notifier, &self.tz_toasts);
        }
        let on = stata.is_some();
        let before = std::mem::replace(
            &mut *self.stata.lock().unwrap_or_else(|e| e.into_inner()),
            stata,
        );
        self.with_state(|s| {
            if on {
                s.sign_in = None;
                s.web_login = Ask::Idle;
            }
            {
                s.rune_lists.client(on);
                s.currency_lists.client(on);
            }
        });
        if on {
            self.ask_runes(false);
            self.ask_currencies();
        }
        before
    }

    fn stata(&self) -> Option<StataHandle> {
        self.stata.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_sign_in(&self, sign_in: Option<SignIn>) {
        self.with_state(|s| s.sign_in = sign_in);
    }

    pub fn open_pairing_page(&self) {
        let url = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.sign_in.as_ref().and_then(|b| b.code.as_ref()).map(PairingCode::link)
        };
        if let Some(url) = url {
            open_pairing_link(&url);
        }
    }

    pub fn pairing_code(&self) -> Option<String> {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.sign_in.as_ref().and_then(|b| b.code.as_ref()).map(|p| p.code.clone())
    }

    pub fn sign_in_presses(&self) -> tokio::sync::mpsc::UnboundedReceiver<()> {
        let (press, presses) = tokio::sync::mpsc::unbounded_channel();
        *self.sign_in_press.lock().unwrap_or_else(|e| e.into_inner()) = Some(press);
        presses
    }

    pub fn sign_in(&self) {
        let press = self.with_state(|s| {
            (s.sign_in.as_mut()).map_or(SignInPress::Nothing, SignIn::press)
        });
        match press {
            SignInPress::Open(url) => open_pairing_link(&url),
            SignInPress::Ask => {
                let heard = (self.sign_in_press.lock().unwrap_or_else(|e| e.into_inner()).as_ref())
                    .is_some_and(|press| press.send(()).is_ok());
                if !heard {
                    self.with_state(|s| {
                        if let Some(block) = s.sign_in.as_mut() {
                            block.issue = Ask::Failed("the pairing has ended".into());
                        }
                    });
                }
            }
            SignInPress::Nothing => {}
        }
    }

    pub fn set_unpair(&self, unpair: Option<std::sync::mpsc::Sender<Unpaired>>) {
        let paired = unpair.is_some();
        *self.unpair.lock().unwrap_or_else(|e| e.into_inner()) = unpair;
        self.with_state(|s| s.paired = paired);
    }

    pub fn paired(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).paired
    }

    pub fn remove_pairing(&self) {
        let unpair = self.unpair.lock().unwrap_or_else(|e| e.into_inner()).take();
        let Some(unpair) = unpair else { return };
        self.with_state(|s| s.paired = false);
        let _ = unpair.send(Unpaired::Removed);
    }

    pub fn waiting_deleted(&self) {
        self.with_state(|s| {
            if let Some(slot) = s.listing.as_mut() {
                slot.waiting_deleted();
            }
        });
    }

    pub fn open_stata(&self) {
        let Some(stata) = self.stata() else { return };
        let asked = self.with_state(|s| !std::mem::replace(&mut s.web_login, Ask::Busy).busy());
        if !asked {
            return;
        }
        let (state, notifier) = (self.state.clone(), self.notifier.clone());
        let site = self.site.clone();
        stata.web_login(move |answer| {
            let ask = match answer {
                stata_client::WebLogin::Url(url) => {
                    if let Some(open) = site
                        .as_deref()
                        .and_then(|site| Self::login_on_site(site, &url))
                    {
                        println!("[Stata] Opening the site, signed in");
                        open_in_browser(&open);
                        Ask::Idle
                    } else {
                        println!("[Stata] Sign-in link not opened: not on the site");
                        Ask::Failed("Not on the site".to_string())
                    }
                }
                stata_client::WebLogin::Failed { why, .. } => {
                    println!("[Stata] No sign-in link: {}", stata_client::printable(&why));
                    Ask::Failed(why)
                }
            };
            state.lock().unwrap_or_else(|e| e.into_inner()).web_login = ask;
            notifier.changed();
        });
    }

    fn login_on_site(site: &str, url: &str) -> Option<String> {
        let Ok(base) = reqwest::Url::parse(site) else {
            return None;
        };
        if !matches!(base.scheme(), "http" | "https") {
            return None;
        }
        let Ok(resolved) = base.join(url) else {
            return None;
        };
        if !matches!(resolved.scheme(), "http" | "https") || base.scheme() != resolved.scheme() {
            return None;
        }
        match (base.host_str(), resolved.host_str()) {
            (Some(site_host), Some(url_host))
                if site_host.eq_ignore_ascii_case(url_host)
                    && base.port_or_known_default() == resolved.port_or_known_default() =>
            {
                Some(resolved.as_str().to_string())
            }
            _ => None,
        }
    }

    pub fn ask_price(&self, generation: u64, item: stata_client::PriceItem) {
        let Some(stata) = self.stata() else { return };
        let realm = crate::realm::current();
        let request = stata_client::PriceRequest {
            economy: realm.economy(),
            item,
        };
        let body = request.body();
        let asking = self.with_state(|s| {
            if s.generation != generation {
                return false;
            }
            let (price, asking) = s.answers.ask(&body, Instant::now());
            s.price = Some(PriceSlot {
                generation,
                realm,
                price,
                body: body.clone(),
            });
            asking
        });
        if !asking {
            return;
        }
        let (state, notifier) = (self.state.clone(), self.notifier.clone());
        let (shown, wanted) = (self.state.clone(), body.clone());
        let still_wanted = move || {
            let mut s = shown.lock().unwrap_or_else(|e| e.into_inner());
            let wanted_now = s.price().is_some_and(|slot| slot.body == wanted);
            if !wanted_now {
                s.answers.dropped(&wanted);
            }
            wanted_now
        };
        stata.price(request, still_wanted, move |reply| {
            println!("{} in {}", price_api::describe(&reply), realm.label());
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            let shown = s.price().is_some_and(|slot| slot.body == body);
            let price = s.answers.answered(body, reply, Instant::now());
            if shown && let Some(slot) = s.price.as_mut() {
                slot.price = price;
                drop(s);
                notifier.changed();
            }
        });
    }

    pub fn ask_market(&self, generation: u64, item: stata_client::PriceItem, socketed: Option<Vec<String>>) {
        self.ask_runes(false);
        let Some(stata) = self.stata() else { return };
        let request = stata_client::MarketRequest {
            economy: crate::realm::current().economy(),
            item: stata_client::MarketItem { item, socketed },
        };
        let body = request.body();
        let asking = self.with_state(|s| {
            if s.generation != generation {
                return false;
            }
            let (market, asking) = s.markets.ask(&body, Instant::now());
            s.market = Some(MarketSlot {
                generation,
                market,
                body: body.clone(),
            });
            asking
        });
        if !asking {
            return;
        }
        let (state, notifier) = (self.state.clone(), self.notifier.clone());
        let (shown, wanted) = (self.state.clone(), body.clone());
        let still_wanted = move || {
            let mut s = shown.lock().unwrap_or_else(|e| e.into_inner());
            let wanted_now = s.market().is_some_and(|slot| slot.body == wanted);
            if !wanted_now {
                s.markets.dropped(&wanted);
            }
            wanted_now
        };
        stata.market(request, still_wanted, move |reply| {
            println!("{}", market_api::describe(&reply));
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            let shown = s.market().is_some_and(|slot| slot.body == body);
            let market = s.markets.answered(body, reply, Instant::now());
            if shown && let Some(slot) = s.market.as_mut() {
                slot.market = market;
                drop(s);
                notifier.changed();
            }
        });
    }

    pub fn ask_runes(&self, again: bool) {
        let Some(stata) = self.stata() else { return };
        let realm = crate::realm::current();
        let etag = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.rune_lists.ask(realm, again, Instant::now())
        };
        let Some(etag) = etag else { return };
        self.notifier.changed();
        let (state, notifier) = (self.state.clone(), self.notifier.clone());
        stata.runes(realm.economy(), etag, move |reply| {
            println!("[Runes] {} in {}", crate::rune_list::describe(&reply), realm.label());
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.rune_lists.answered(realm, reply, Instant::now());
            drop(s);
            notifier.changed();
        });
    }

    pub fn ask_currencies(&self) {
        let Some(stata) = self.stata() else { return };
        let realm = crate::realm::current();
        let etag = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.currency_lists.ask(realm, Instant::now())
        };
        let Some(etag) = etag else { return };
        self.notifier.changed();
        let (state, notifier) = (self.state.clone(), self.notifier.clone());
        stata.currencies(realm.economy(), etag, move |reply| {
            println!("[Currencies] {} in {}", crate::currency_list::describe(&reply), realm.label());
            let mut s = state.lock().unwrap_or_else(|e| e.into_inner());
            s.currency_lists.answered(realm, reply, Instant::now());
            drop(s);
            notifier.changed();
        });
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let result = f(&mut self.state.lock().unwrap_or_else(|e| e.into_inner()));
        self.notifier.changed();
        result
    }

    pub fn begin(&self) -> u64 {
        let cursor = cursor_pos();
        self.with_state(|s| {
            s.generation += 1;
            s.phase = Phase::Capturing;
            s.since = Instant::now();
            s.cursor = cursor;
            if matches!(s.web_login, Ask::Failed(_)) {
                s.web_login = Ask::Idle;
            }
            s.generation
        })
    }

    pub fn update(&self, generation: u64, phase: Phase) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if s.generation != generation {
            return;
        }
        s.phase = phase;
        s.since = Instant::now();
        drop(s);
        self.notifier.changed();
    }

    pub fn fail_running(&self, message: &str) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let running = match s.phase {
            Phase::Capturing | Phase::Working { .. } => true,
            _ => false,
        };
        if !running {
            return;
        }
        s.phase = Phase::Failed {
            message: message.into(),
        };
        s.since = Instant::now();
        drop(s);
        self.notifier.changed();
    }

    pub fn site(&self) -> Option<&str> {
        self.site.as_deref()
    }

    pub fn can_list(&self) -> bool {
        self.stata().is_some()
    }

    pub fn set_capture(&self, generation: u64, mut capture: Capture) {
        let stata = self.stata().is_some();
        let ocr_input = capture.ocr_input.take();
        self.with_state(|s| {
            if s.generation == generation && (stata || s.sign_in.is_some()) {
                s.listing = Some(ListSlot {
                    generation,
                    capture: Arc::new(capture),
                    listing: None,
                    status: ListStatus::Unsent,
                    report: Reporting {
                        ocr_input,
                        ..Reporting::default()
                    },
                });
            }
        })
    }

    pub fn list(&self, generation: u64, shown: &D2Item) {
        let Some(stata) = &self.stata() else { return };
        let (capture, built, market) = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let market = s.market_body(generation);
            match s.list_slot(generation) {
                Some(slot) if slot.status.can_send() => {
                    slot.status = ListStatus::Sending;
                    (slot.capture.clone(), slot.listing.clone(), market)
                }
                _ => return,
            }
        };
        let mut item = list_item(&capture, shown);
        let looks = stata.looks();
        let build = move || match built {
            Some(listing) => Ok(listing),
            None => {
                if let Some(looks) = looks {
                    stata::set_look(&mut item, &capture, &looks);
                }
                let crop = &capture.crop;
                let webp = stata_client::encode_crop(crop.as_raw(), crop.width(), crop.height())
                    .map_err(|e| e.to_string())?;
                let listing = stata_client::Listing::new(item, webp);
                println!(
                    "[Stata] Listing {} ({} lines, crop {} KB)",
                    listing.key,
                    listing.item.lines.len(),
                    listing.crop.len() / 1024
                );
                Ok(listing)
            }
        };
        let overlay = self.clone();
        stata.build_and_send(build, move |listing, outcome| {
            println!("[Stata] {}", stata_client::printable(&outcome.panel_text()));
            let auto = overlay.auto_reports.load(Relaxed);
            let refused = overlay.with_state(|s| {
                s.listed(&outcome, market.as_deref());
                let slot = s.list_slot(generation)?;
                slot.listing = listing.or(slot.listing.take());
                slot.status = ListStatus::Done(outcome);
                auto.then(|| slot.auto_refused()).flatten()
            });
            if let (Some(refused), Some(stata)) = (refused, overlay.stata()) {
                send_read_report(&stata, &overlay.state, &overlay.notifier, (generation, false), refused);
            }
        });
    }

    pub fn set_auto_reports(&self, on: bool) {
        self.auto_reports.store(on, Relaxed);
    }

    pub fn report_dialog(&self, generation: u64, open: bool) {
        self.with_state(|s| {
            if let Some(slot) = s.list_slot(generation) {
                slot.report.dialog = open;
            }
        });
    }

    pub fn set_report_note(&self, generation: u64, text: &str) {
        let note: String = text.trim().chars().take(stata_client::MAX_NOTE_CHARS).collect();
        self.with_state(|s| {
            if let Some(slot) = s.list_slot(generation) {
                slot.report.note = note;
            }
        });
    }

    pub fn send_report(&self, generation: u64, shown: &D2Item) {
        let Some(stata) = self.stata() else { return };
        let (capture, listed, jpeg) = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match s.list_slot(generation) {
                Some(slot) if slot.report.can_send() => (
                    slot.capture.clone(),
                    slot.listing.as_ref().map(|listing| listing.item.clone()),
                    slot.report.ocr_input.clone(),
                ),
                _ => return,
            }
        };
        let Some(jpeg) = jpeg else { return };
        let item = listed.unwrap_or_else(|| list_item(&capture, shown));
        let report = self.with_state(|s| {
            let slot = s.list_slot(generation)?;
            let report = slot.report(ReportKind::Reported, Trigger::User, &item).with_note(&slot.report.note);
            slot.report.dialog = false;
            slot.report.status = ReportStatus::Sending;
            Some(report)
        });
        if let Some(report) = report {
            send_read_report(&stata, &self.state, &self.notifier, (generation, true), (report, capture, jpeg));
        }
    }

    pub fn report_if_flagged(&self, generation: u64, shown: &D2Item) {
        if !self.auto_reports.load(Relaxed) {
            return;
        }
        let Some(stata) = self.stata() else { return };
        let capture = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            match s.list_slot(generation) {
                Some(slot) if !slot.report.auto && slot.report.ocr_input.is_some() => slot.capture.clone(),
                _ => return,
            }
        };
        let item = list_item(&capture, shown);
        if !stata::has_unknown_lines(&item) {
            return;
        }
        let flagged = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            s.list_slot(generation).filter(|slot| !slot.report.auto).and_then(|slot| {
                slot.report.auto = true;
                let jpeg = slot.report.ocr_input.clone()?;
                Some((slot.report(ReportKind::Flagged, Trigger::Auto, &item), slot.capture.clone(), jpeg))
            })
        };
        if let Some(flagged) = flagged {
            send_read_report(&stata, &self.state, &self.notifier, (generation, false), flagged);
        }
    }

    pub fn hide(&self) {
        self.with_state(|s| {
            s.generation += 1;
            s.phase = Phase::Hidden;
            s.interactive = false;
        })
    }

    pub fn hide_shown(&self) -> bool {
        let shown = {
            let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            !matches!(s.phase, Phase::Hidden)
        };
        if shown {
            self.hide();
        }
        shown
    }

    pub fn dismiss_toast(&self) -> bool {
        let shown = {
            let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
            let shown = s.toast().is_some();
            if shown {
                s.toast = None;
            }
            shown
        };
        if shown {
            self.notifier.changed();
        }
        shown
    }

    pub fn set_tz_toasts(&self, toasts: TzToasts) {
        *self.tz_toasts.lock().unwrap_or_else(|e| e.into_inner()) = toasts;
    }

    pub async fn wait_until_hidden(&self) {
        let deadline = Instant::now() + HIDE_TIMEOUT;
        loop {
            let (visible, hidden_at) = {
                let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
                (s.window_visible, s.hidden_at)
            };
            if !visible {
                if let Some(rest) = COMPOSITOR_DELAY.checked_sub(hidden_at.elapsed()) {
                    tokio::time::sleep(rest).await;
                }
                return;
            }
            if Instant::now() >= deadline {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

fn watch_tz_alerts(
    stata: &StataHandle,
    state: &Arc<Mutex<State>>,
    notifier: &Arc<dyn Notifier>,
    tz_toasts: &Arc<Mutex<TzToasts>>,
) {
    let (state, notifier) = (state.clone(), notifier.clone());
    let tz_toasts = tz_toasts.clone();
    stata.on_tz_alerts(move |alerts| {
        state.lock().unwrap_or_else(|e| e.into_inner()).tz_alerts = alerts.to_vec();
        let toasts = *tz_toasts.lock().unwrap_or_else(|e| e.into_inner());
        let mut shown = load_tz_shown();
        let before = shown.clone();
        let fresh = fresh_alert(alerts, &mut shown, chrono::Utc::now(), toasts);
        if shown != before {
            save_tz_shown(&shown);
        }
        match fresh {
            Some(alert) => show_toast(&state, &*notifier, alert),
            None => notifier.changed(),
        }
    });
}

fn show_toast(state: &Mutex<State>, notifier: &dyn Notifier, alert: TzAlert) {
    state.lock().unwrap_or_else(|e| e.into_inner()).toast = Some(Toast {
        alert,
        since: Instant::now(),
    });
    notifier.changed();
    notifier.changed_after(TOAST_TIME);
}

fn fresh_alert(
    alerts: &[TzAlert],
    shown: &mut Vec<String>,
    now: chrono::DateTime<chrono::Utc>,
    toasts: TzToasts,
) -> Option<TzAlert> {
    let mut fresh: Option<&TzAlert> = None;
    for alert in alerts {
        let unstarred = format!("{}:unstarred", alert.id);
        let seen = shown.contains(&alert.id) || (!alert.starred && shown.contains(&unstarred));
        if alert.ends_at > now && !seen {
            if toasts.toasts(alert) {
                shown.push(alert.id.clone());
                if fresh.is_none_or(|newest| alert.starts_at >= newest.starts_at) {
                    fresh = Some(alert);
                }
            } else {
                shown.push(if alert.starred { alert.id.clone() } else { unstarred });
            }
        }
    }
    let over = shown.len().saturating_sub(TZ_SHOWN_KEPT);
    shown.drain(..over);
    fresh.cloned()
}

fn load_tz_shown() -> Vec<String> {
    crate::read_small(Path::new(TZ_SHOWN_FILE), TZ_SHOWN_MAX)
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

fn save_tz_shown(shown: &[String]) {
    if let Ok(json) = serde_json::to_string(shown)
        && let Err(e) = std::fs::write(TZ_SHOWN_FILE, json)
    {
        eprintln!("[Overlay] Failed to save {}: {}", TZ_SHOWN_FILE, e);
    }
}

pub const FONT_SCALE_MIN: f32 = 0.7;
pub const FONT_SCALE_MAX: f32 = 2.0;
pub const FONT_SCALE_STEP: f32 = 0.1;
pub const FONT_SCALE_DEFAULT: f32 = 1.2;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Skin {
    Horadric,
    Obsidian,
    Ledger,
    Ember,
    Mono,
    Islands,
    #[default]
    Palette,
    MooAmp,
}

impl Skin {
    pub const ALL: [Skin; 8] = [
        Skin::Horadric,
        Skin::Obsidian,
        Skin::Ledger,
        Skin::Ember,
        Skin::Mono,
        Skin::Islands,
        Skin::Palette,
        Skin::MooAmp,
    ];

    pub fn listed(found: bool) -> &'static [Skin] {
        if found {
            &Skin::ALL
        } else {
            &Skin::ALL[..Skin::ALL.len() - 1]
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Skin::Horadric => "Horadric",
            Skin::Obsidian => "Obsidian",
            Skin::Ledger => "Ledger",
            Skin::Ember => "Ember",
            Skin::Mono => "Mono",
            Skin::Islands => "Islands",
            Skin::Palette => "Palette",
            Skin::MooAmp => "MooAmp",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Section {
    Stats,
    Market,
}

fn folded_sections<'de, D>(deserializer: D) -> Result<Vec<Section>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let values = Vec::<serde_json::Value>::deserialize(deserializer)?;
    Ok(values
        .into_iter()
        .filter_map(|value| match value.as_str() {
            Some("stats") => Some(Section::Stats),
            Some("market") => Some(Section::Market),
            _ => None,
        })
        .collect())
}

#[derive(Serialize, Deserialize)]
pub struct Settings {
    pub font_scale: f32,
    #[serde(default = "trades_at_first")]
    pub show_sold: bool,
    #[serde(default = "trades_at_first")]
    pub show_open: bool,
    #[serde(default)]
    pub payable: bool,
    #[serde(default)]
    pub wiki_class: usize,
    #[serde(default)]
    pub wiki_topic: usize,
    #[serde(default)]
    pub wiki_page: usize,
    #[serde(default)]
    pub wiki_layout: u32,
    #[serde(default)]
    pub wiki_base: usize,
    #[serde(default = "top_band")]
    pub wiki_band: usize,
    #[serde(default)]
    pub skin: Skin,
    #[serde(default)]
    pub verbose: bool,
    #[serde(default, deserialize_with = "folded_sections")]
    pub folded: Vec<Section>,
    #[serde(default)]
    pub fixed_position: bool,
    #[serde(default)]
    pub panel_at: Option<(i32, i32)>,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub mooamp_found: bool,
    #[serde(default)]
    pub copy_with_tooltip: bool,
    #[serde(default = "on")]
    pub tz_notify: bool,
    #[serde(default = "on")]
    pub tz_sound: bool,
    #[serde(default = "on")]
    pub tz_favs_only: bool,
    #[serde(default)]
    pub tz_footer: bool,
    #[serde(default)]
    pub auto_reports: bool,
}

fn on() -> bool {
    true
}

fn trades_at_first() -> bool {
    true
}

fn top_band() -> usize {
    wiki::BANDS.len() - 1
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_scale: FONT_SCALE_DEFAULT,
            show_sold: trades_at_first(),
            show_open: trades_at_first(),
            payable: false,
            wiki_class: 0,
            wiki_topic: 0,
            wiki_page: 0,
            wiki_layout: wiki::WIKI_LAYOUT,
            wiki_base: 0,
            wiki_band: top_band(),
            skin: Skin::default(),
            verbose: false,
            folded: Vec::new(),
            fixed_position: false,
            panel_at: None,
            pinned: false,
            mooamp_found: false,
            copy_with_tooltip: false,
            tz_notify: true,
            tz_sound: true,
            tz_favs_only: true,
            tz_footer: false,
            auto_reports: false,
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        let mut settings: Self = crate::read_small(Path::new(SETTINGS_FILE), SETTINGS_MAX)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        settings.upgrade_wiki_layout();
        settings
    }

    fn upgrade_wiki_layout(&mut self) {
        if self.wiki_layout < wiki::WIKI_LAYOUT {
            (self.wiki_topic, self.wiki_page) =
                wiki::from_old_layout(self.wiki_topic, self.wiki_page);
            self.wiki_layout = wiki::WIKI_LAYOUT;
        }
    }

    pub fn wiki_sockets(&self) -> bool {
        wiki::Topic::shows_sockets(self.wiki_topic, self.wiki_page)
    }

    pub fn save(&self) {
        if let Ok(json) = serde_json::to_string_pretty(self)
            && let Err(e) = std::fs::write(SETTINGS_FILE, json)
        {
            eprintln!("[Overlay] Failed to save {}: {}", SETTINGS_FILE, e);
        }
    }

    pub fn change_font_scale(&mut self, delta: f32) {
        let scale = (self.font_scale + delta).clamp(FONT_SCALE_MIN, FONT_SCALE_MAX);
        self.font_scale = (scale * 10.0).round() / 10.0;
        self.save();
    }

    pub fn skins(&self) -> &'static [Skin] {
        Skin::listed(self.mooamp_found)
    }

    pub fn pick_skin(&mut self, name: &str) -> bool {
        match self.skins().iter().find(|s| s.name() == name) {
            Some(&skin) => {
                self.skin = skin;
                true
            }
            None => false,
        }
    }

    pub fn find_mooamp(&mut self) -> bool {
        if self.mooamp_found {
            return false;
        }
        self.mooamp_found = true;
        self.skin = Skin::MooAmp;
        true
    }

    pub fn toggle_fold(&mut self, section: Section) {
        match self.folded.iter().position(|&s| s == section) {
            Some(i) => {
                self.folded.remove(i);
            }
            None => self.folded.push(section),
        }
        self.save();
    }

    pub fn set_base(&mut self, i: usize) {
        let Some(base) = wiki::SOCKET_BASES.get(i) else {
            return;
        };
        if !base.drops_in(self.wiki_band) {
            self.wiki_band = top_band();
        }
        self.wiki_base = i;
        self.save();
    }

    pub fn pick_base_of(&mut self, item: &D2Item) {
        if item.rarity != "Normal" {
            return;
        }
        if let Some(i) = item.base_item.as_deref().and_then(wiki::SocketBase::find) {
            self.set_base(i);
        }
    }
}

pub fn cursor_pos() -> Option<(i32, i32)> {
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

pub fn cursor_over(rect: Option<PxRect>) -> bool {
    rect.is_some_and(|rect| {
        cursor_pos().is_some_and(|(x, y)| rect.expand(3.0).contains(x as f32, y as f32))
    })
}

pub fn panel_position(
    anchor: Option<Bbox>,
    cursor: Option<(i32, i32)>,
    pixels_per_point: f32,
    screen: PxRect,
    outer_width: f32,
) -> (f32, f32) {
    let anchor =
        anchor.or_else(|| cursor.map(|(x, y)| (x.max(0) as u32, y.max(0) as u32, CURSOR_WIDTH, 0)));
    let Some((x, y, w, _h)) = anchor else {
        return (screen.x + screen.w / 2.0 - outer_width / 2.0, screen.y + 40.0);
    };
    let left = x as f32 / pixels_per_point;
    let right = (x + w) as f32 / pixels_per_point;
    let top = y as f32 / pixels_per_point;

    let px = if right + TOOLTIP_GAP + outer_width <= screen.right() {
        right + TOOLTIP_GAP
    } else {
        (left - TOOLTIP_GAP - outer_width).max(screen.x + 8.0)
    };
    (px, top.max(screen.y + 8.0))
}
