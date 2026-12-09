use crate::window::{self, Hwnd, PxRect};
use bazar_core::panel::view::{self, Caps, Local, Mode};
use bazar_core::panel::{
    MESSAGE_TIMEOUT, Notifier, Overlay, Phase, Settings, State, is_diablo_active, panel_position,
};
use bazar_core::pipeline::Bbox;
use serde::Serialize;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};

const HEIGHT_SHARE: (i32, i32) = (4, 5);
const SCREEN_MARGIN: f64 = 8.0;
const POLL_SHOWN: Duration = Duration::from_millis(50);
const POLL_HIDDEN: Duration = Duration::from_millis(250);
const REVEAL_TIMEOUT: Duration = Duration::from_millis(300);
const SIZE_GRACE: Duration = Duration::from_millis(150);
const PAGE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

pub struct Bridge {
    app: AppHandle,
    pub overlay: OnceLock<Overlay>,
    pub ui: Mutex<Ui>,
    wake: Mutex<Wake>,
    woken: Condvar,
}

pub struct Ui {
    pub local: Local,
    pub settings: Settings,
    pub win: Win,
    last: Option<serde_json::Value>,
    seq: u64,
    chimed: Option<String>,
    pub update: crate::update::Notice,
    runes_shown: bool,
}

pub struct Win {
    pub label: String,
    hwnd: Hwnd,
    scale: f64,
    placement: Placement,
    alone: bool,
    content: Option<(i32, i32)>,
    sized_seq: u64,
    sent_at: Instant,
    placed: Option<PxRect>,
    revealed: bool,
    pending: Option<Instant>,
    accepts_mouse: Option<bool>,
    hits: Hits,
    moved: Option<(i32, i32)>,
    moved_for: u64,
    drag_from: Option<(i32, i32)>,
    unanswered: Option<Instant>,
}

#[derive(Default, Clone, serde::Deserialize)]
pub struct Hits {
    buttons: Option<CssRect>,
    wiki: Option<CssRect>,
    picker: Option<CssRect>,
    #[serde(default)]
    folds: Vec<CssRect>,
}

#[derive(Clone, Copy, serde::Deserialize)]
pub struct CssRect {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Clone, Copy, PartialEq)]
enum Placement {
    Beside {
        anchor: Option<Bbox>,
        cursor: Option<(i32, i32)>,
    },
    Center,
    TopMiddle,
}

#[derive(Default)]
struct Wake {
    now: bool,
    due: Option<Instant>,
}

#[derive(Serialize, Clone)]
struct Payload<'a> {
    seq: u64,
    view: &'a serde_json::Value,
}

impl Notifier for Bridge {
    fn changed(&self) {
        lock(&self.wake).now = true;
        self.woken.notify_one();
    }

    fn changed_after(&self, after: Duration) {
        let at = Instant::now() + after;
        {
            let mut wake = lock(&self.wake);
            wake.due = Some(wake.due.map_or(at, |due| due.min(at)));
        }
        self.woken.notify_one();
    }
}

impl Ui {
    pub fn toggle_fixed(&mut self) {
        let settings = &mut self.settings;
        settings.fixed_position ^= true;
        if settings.fixed_position && settings.panel_at.is_none() {
            settings.panel_at = self.win.placed.map(|p| (p.x, p.y));
        }
        settings.save();
    }
}

impl Bridge {
    pub fn new(app: AppHandle, hwnd: Hwnd, scale: f64) -> Arc<Bridge> {
        Arc::new(Bridge {
            app,
            overlay: OnceLock::new(),
            ui: Mutex::new(Ui {
                local: Local::default(),
                settings: Settings::load(),
                win: Win {
                    label: "main".into(),
                    hwnd,
                    scale,
                    placement: Placement::Center,
                    alone: false,
                    content: None,
                    sized_seq: 0,
                    sent_at: Instant::now(),
                    placed: None,
                    revealed: false,
                    pending: None,
                    accepts_mouse: None,
                    hits: Hits::default(),
                    moved: None,
                    moved_for: 0,
                    drag_from: None,
                    unanswered: None,
                },
                last: None,
                seq: 0,
                chimed: None,
                update: Default::default(),
                runes_shown: false,
            }),
            wake: Mutex::new(Wake::default()),
            woken: Condvar::new(),
        })
    }

    pub fn set_overlay(&self, overlay: Overlay) {
        let _ = self.overlay.set(overlay);
        self.changed();
    }

    pub fn resend(&self) {
        lock(&self.ui).last = None;
        self.changed();
    }

    pub fn swap_window(&self, label: String, hwnd: Hwnd, scale: f64) {
        let mut ui = lock(&self.ui);
        let win = &mut ui.win;
        win.label = label;
        win.hwnd = hwnd;
        win.scale = scale;
        win.content = None;
        win.placed = None;
        win.revealed = false;
        win.pending = None;
        win.accepts_mouse = None;
        win.hits = Hits::default();
        win.drag_from = None;
        win.unanswered = None;
        ui.last = None;
        if let Some(overlay) = self.overlay.get() {
            let mut s = lock(&overlay.state);
            if s.window_visible {
                s.window_visible = false;
                s.hidden_at = Instant::now();
            }
            store_hits(&ui.win, &mut s);
        }
    }

    pub fn start_threads(self: &Arc<Self>) {
        let bridge = self.clone();
        std::thread::spawn(move || {
            loop {
                bridge.wait();
                if std::panic::catch_unwind(AssertUnwindSafe(|| bridge.publish())).is_err() {
                    eprintln!("[Tauri] Publishing the view panicked: the panel is closed, the publisher goes on");
                    if let Some(overlay) = bridge.overlay.get() {
                        overlay.dismiss_toast();
                        overlay.hide_shown();
                    }
                }
            }
        });
        let bridge = self.clone();
        std::thread::spawn(move || {
            loop {
                let shown = lock(&bridge.ui).win.revealed;
                std::thread::sleep(if shown { POLL_SHOWN } else { POLL_HIDDEN });
                let app = bridge.app.clone();
                let sync = move || app.state::<Arc<Bridge>>().sync();
                if bridge.app.run_on_main_thread(sync).is_err() {
                    return;
                }
            }
        });
    }

    fn wait(&self) {
        let mut wake = lock(&self.wake);
        loop {
            if wake.now {
                break;
            }
            match wake.due {
                Some(due) => {
                    let now = Instant::now();
                    if due <= now {
                        break;
                    }
                    wake = self.woken.wait_timeout(wake, due - now).unwrap_or_else(|e| e.into_inner()).0;
                }
                None => wake = self.woken.wait(wake).unwrap_or_else(|e| e.into_inner()),
            }
        }
        *wake = Wake::default();
    }

    fn publish(self: &Arc<Self>) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let mut guard = lock(&self.ui);
        let ui = &mut *guard;
        let (sw, _) = window::screen_size();
        let caps = Caps {
            can_list: overlay.can_list(),
            screen_width: (sw as f64 / ui.win.scale) as f32,
            in_game: is_diablo_active(),
        };
        let (view, placement, alone) = {
            let mut s = lock(&overlay.state);
            if let Phase::Failed { .. } = s.phase {
                match MESSAGE_TIMEOUT.checked_sub(s.since.elapsed()) {
                    Some(left) => self.changed_after(left),
                    None => {
                        s.phase = Phase::Hidden;
                        s.interactive = false;
                    }
                }
            }
            if let Some(left) = s.toast_left() {
                self.changed_after(left);
            }
            if ui.settings.tz_footer
                && let Some(left) = s.next_tz_left(chrono::Utc::now())
            {
                self.changed_after(left);
            }
            if !matches!(s.phase, Phase::Hidden) {
                s.interactive = true;
            }
            ui.local.follow(&s, &mut ui.settings);
            let alone = s.toast_alone(ui.settings.pinned, caps.in_game);
            (
                view::view(&s, &ui.settings, &ui.local, &caps),
                placement(&s, &ui.local, alone),
                alone,
            )
        };
        ui.win.placement = placement;
        ui.win.alone = alone;
        if alone {
            ui.win.drag_from = None;
        }
        let mut chime = false;
        if let Some(toast) = &view.toast
            && ui.chimed.as_deref() != Some(toast.id.as_str())
        {
            ui.chimed = Some(toast.id.clone());
            chime = toast.sound;
        }
        let runes_opened = {
            let shown = view.mode == Mode::Wiki
                && bazar_core::wiki::TOPICS.get(ui.settings.wiki_topic) == Some(&bazar_core::wiki::Topic::Runes);
            let opened = shown && !ui.runes_shown;
            ui.runes_shown = shown;
            opened
        };
        if view.generation != ui.win.moved_for {
            ui.win.moved = None;
            ui.win.drag_from = None;
            ui.win.moved_for = view.generation;
        }
        let mut value = match serde_json::to_value(&view) {
            Ok(value) => value,
            Err(e) => {
                eprintln!("[Tauri] The view didn't serialize: {e}");
                return;
            }
        };
        if let Some(notice) = crate::update::view(&ui.update, view.mode)
            && let Some(object) = value.as_object_mut()
        {
            object.insert("update".into(), notice);
        }
        let fresh = (ui.last.as_ref() != Some(&value)).then(|| {
            ui.seq += 1;
            ui.win.sent_at = Instant::now();
            if view.mode == Mode::Hidden {
                ui.win.unanswered = None;
            } else {
                ui.win.unanswered.get_or_insert(ui.win.sent_at);
            }
            if view.mode == Mode::Toast {
                ui.win.hits = Hits::default();
            }
            ui.last = Some(value.clone());
            (ui.seq, value)
        });
        drop(guard);
        if chime {
            crate::chime::play();
        }
        if runes_opened {
            overlay.ask_runes(true);
        }
        if let Some((seq, view)) = fresh
            && let Err(e) = self.app.emit("panel", Payload { seq, view: &view })
        {
            eprintln!("[Tauri] emit panel failed: {e}");
        }
        let app = self.app.clone();
        let _ = self
            .app
            .run_on_main_thread(move || app.state::<Arc<Bridge>>().sync());
    }

    pub fn sync(&self) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let mut ui = lock(&self.ui);
        if ui.win.unanswered.is_some_and(|since| since.elapsed() > PAGE_TIMEOUT) {
            println!("[Tauri] The page doesn't answer: reloaded");
            ui.win.unanswered = None;
            ui.last = None;
            if let Some(page) = self.app.get_webview_window(&ui.win.label)
                && let Err(e) = page.reload()
            {
                eprintln!("[Tauri] Reload failed: {e}");
            }
        }
        let seq = ui.seq;
        let fixed = fixed_at(&ui.settings);
        let on_top = ui.settings.pinned;
        let win = &mut ui.win;
        let mut s = lock(&overlay.state);
        let alone = s.toast().is_some() && s.toast_alone(on_top, is_diablo_active());
        if alone != win.alone {
            self.changed();
        }
        if !s.wants_window_on_top(on_top) {
            conceal(win, &mut s);
            return;
        }
        if let Some(size) = win.content {
            let moved = win.moved.filter(|_| !win.alone);
            let rect = place_rect(win.placement, moved, fixed, size, win.scale);
            if win.placed != Some(rect) {
                window::place(win.hwnd, rect);
                win.placed = Some(rect);
            }
        }
        if !win.revealed && win.pending.is_none() {
            if win.sized_seq == seq || win.sent_at.elapsed() > SIZE_GRACE {
                win.pending = Some(Instant::now());
                s.window_visible = true;
                if let Err(e) = self.app.emit("repaint", ()) {
                    eprintln!("[Tauri] emit repaint failed: {e}");
                }
            }
        } else if win.pending.is_some_and(|since| since.elapsed() > REVEAL_TIMEOUT) {
            println!("[Tauri] No `painted` from the page in time, shown anyway");
            reveal(win, &mut s);
        }
        store_hits(win, &mut s);
        let interactive = s.interactive && !win.alone;
        let over =
            win.revealed && (interactive || win.drag_from.is_some() || s.cursor_over_buttons());
        if win.accepts_mouse != Some(over) {
            win.accepts_mouse = Some(over);
            window::set_accepts_mouse(win.hwnd, over);
        }
    }

    pub fn content_size(&self, seq: u64, w: f64, h: f64) {
        {
            let mut ui = lock(&self.ui);
            if seq != ui.seq {
                return;
            }
            let scale = ui.win.scale;
            ui.win.content = Some(((w * scale).ceil() as i32, (h * scale).ceil() as i32));
            ui.win.sized_seq = seq;
            ui.win.unanswered = None;
        }
        self.sync();
    }

    pub fn painted(&self, seq: u64) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let mut ui = lock(&self.ui);
        if seq != ui.seq || ui.win.sized_seq != seq {
            return;
        }
        let mut s = lock(&overlay.state);
        if ui.win.pending.is_some() && s.wants_window_on_top(ui.settings.pinned) {
            reveal(&mut ui.win, &mut s);
            store_hits(&ui.win, &mut s);
        }
    }

    pub fn drag(&self, what: &str, dx: f64, dy: f64) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let mut guard = lock(&self.ui);
        let ui = &mut *guard;
        let win = &mut ui.win;
        match what {
            "start" if win.alone => {}
            "start" => win.drag_from = win.placed.map(|p| (p.x, p.y)),
            "move" => {
                let (Some((x, y)), Some(size)) = (win.drag_from, win.content) else {
                    return;
                };
                let k = win.scale;
                win.moved = Some((x + (dx * k).round() as i32, y + (dy * k).round() as i32));
                let rect = place_rect(win.placement, win.moved, None, size, k);
                if win.placed != Some(rect) {
                    window::place(win.hwnd, rect);
                    win.placed = Some(rect);
                    store_hits(win, &mut lock(&overlay.state));
                }
            }
            _ => {
                let dragged = win.drag_from.take().is_some() && win.moved.is_some();
                let settings = &mut ui.settings;
                if dragged
                    && settings.fixed_position
                    && matches!(win.placement, Placement::Beside { .. })
                    && let Some(p) = win.placed
                {
                    settings.panel_at = Some((p.x, p.y));
                    settings.save();
                }
            }
        }
    }

    pub fn hit_rects(&self, hits: Hits) {
        let Some(overlay) = self.overlay.get() else {
            return;
        };
        let mut ui = lock(&self.ui);
        ui.win.hits = hits;
        store_hits(&ui.win, &mut lock(&overlay.state));
    }
}

fn placement(s: &State, local: &Local, alone: bool) -> Placement {
    let cursor = s.cursor;
    match &s.phase {
        _ if alone => Placement::TopMiddle,
        Phase::Wiki => Placement::Center,
        Phase::Working { anchor } => Placement::Beside {
            anchor: *anchor,
            cursor,
        },
        Phase::Done { anchor, .. } => Placement::Beside {
            anchor: Some(*anchor),
            cursor,
        },
        _ if local.wiki => Placement::Center,
        _ => Placement::Beside {
            anchor: None,
            cursor,
        },
    }
}

fn fixed_at(settings: &Settings) -> Option<(i32, i32)> {
    settings.panel_at.filter(|_| settings.fixed_position)
}

fn place_rect(
    placement: Placement,
    moved: Option<(i32, i32)>,
    fixed: Option<(i32, i32)>,
    size: (i32, i32),
    scale: f64,
) -> PxRect {
    place_on(window::screen_size(), placement, moved, fixed, size, scale)
}

fn place_on(
    (sw, sh): (i32, i32),
    placement: Placement,
    moved: Option<(i32, i32)>,
    fixed: Option<(i32, i32)>,
    (w, h): (i32, i32),
    scale: f64,
) -> PxRect {
    let h = h.min(sh * HEIGHT_SHARE.0 / HEIGHT_SHARE.1);
    let margin = (SCREEN_MARGIN * scale).round() as i32;
    let fixed = fixed.filter(|_| matches!(placement, Placement::Beside { .. }));
    let (x, y) = match (moved.or(fixed), placement) {
        (Some((x, y)), _) => (x.min(sw - w).max(0), y),
        (None, Placement::Center) => ((sw - w) / 2, (sh - h) / 2),
        (None, Placement::TopMiddle) => ((sw - w) / 2, margin),
        (None, Placement::Beside { anchor, cursor }) => {
            let k = scale as f32;
            let screen = bazar_core::px_rect::PxRect::new(0.0, 0.0, sw as f32 / k, sh as f32 / k);
            let (x, y) = panel_position(anchor, cursor, k, screen, w as f32 / k);
            ((x * k).round() as i32, (y * k).round() as i32)
        }
    };
    let y = y.min(sh - margin - h).max(margin);
    PxRect { x, y, w, h }
}

fn conceal(win: &mut Win, s: &mut State) {
    win.drag_from = None;
    if win.revealed || win.pending.is_some() {
        window::set_cloaked(win.hwnd, true);
        win.revealed = false;
        win.pending = None;
    }
    if s.window_visible {
        s.window_visible = false;
        s.hidden_at = Instant::now();
    }
    store_hits(win, s);
    if win.accepts_mouse != Some(false) {
        win.accepts_mouse = Some(false);
        window::set_accepts_mouse(win.hwnd, false);
    }
}

fn reveal(win: &mut Win, s: &mut State) {
    window::set_cloaked(win.hwnd, false);
    window::raise(win.hwnd);
    win.revealed = true;
    win.pending = None;
    s.window_visible = true;
}

fn store_hits(win: &Win, s: &mut State) {
    let on_screen = win.revealed || win.pending.is_some();
    let origin = win.placed.filter(|_| on_screen);
    let px = |rect: Option<CssRect>| {
        let (o, r) = (origin?, rect?);
        let k = win.scale;
        Some(bazar_core::px_rect::PxRect::new(
            (o.x as f64 + r.x * k) as f32,
            (o.y as f64 + r.y * k) as f32,
            (r.w * k) as f32,
            (r.h * k) as f32,
        ))
    };
    s.buttons_px = px(win.hits.buttons);
    s.wiki_px = px(win.hits.wiki);
    s.picker_px = px(win.hits.picker);
    s.folds_px = (win.hits.folds.iter()).filter_map(|&r| px(Some(r))).collect();
}
