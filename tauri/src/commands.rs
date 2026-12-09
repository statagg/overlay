use crate::bridge::{Bridge, Hits, lock};
use crate::window::{self, Hwnd, PxRect};
use bazar_core::panel::view::ICONS_DIR;
use bazar_core::panel::{FONT_SCALE_STEP, Notifier, Phase, Section, TzToasts};
use bazar_core::pipeline::Bbox;
use bazar_core::wiki;
use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;
use tauri::{AppHandle, Manager, State};

const SLOW_FPS: f64 = 30.0;
const SLOW_MIN_FRAMES: u32 = 10;
const ICON_MAX: u64 = 4 * 1024 * 1024;

type Shared<'a> = State<'a, Arc<Bridge>>;

#[tauri::command]
pub fn ready(bridge: Shared<'_>) {
    match crate::crash::since_failure() {
        Some(t) => println!("[Tauri] Page ready, {} ms after the browser process failed", t.as_millis()),
        None => println!("[Tauri] Page ready"),
    }
    bridge.resend();
}

#[tauri::command]
pub async fn icons() -> HashMap<String, String> {
    let mut icons = HashMap::new();
    for entry in std::fs::read_dir(ICONS_DIR).into_iter().flatten().flatten() {
        let path = entry.path();
        let Some(name) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|_| path.extension().is_some_and(|e| e == "png"))
        else {
            continue;
        };
        if let Some(bytes) = bazar_core::read_small(&path, ICON_MAX) {
            icons.insert(
                name.to_string(),
                format!("data:image/png;base64,{}", base64(&bytes)),
            );
        }
    }
    icons
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from_be_bytes([
            0,
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ]);
        out.push(TABLE[(n >> 18) as usize & 63] as char);
        out.push(TABLE[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { TABLE[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[n as usize & 63] as char } else { '=' });
    }
    out
}

#[tauri::command]
pub fn content_size(bridge: Shared<'_>, seq: u64, w: f64, h: f64) {
    bridge.content_size(seq, w, h);
}

#[tauri::command]
pub fn hit_rects(bridge: Shared<'_>, hits: Hits) {
    bridge.hit_rects(hits);
}

#[tauri::command]
pub fn painted(bridge: Shared<'_>, seq: u64) {
    bridge.painted(seq);
}

#[tauri::command]
pub fn fps(frames: u32, seconds: f64) {
    let fps = frames as f64 / seconds.max(0.001);
    if frames >= SLOW_MIN_FRAMES && fps < SLOW_FPS {
        println!("[Overlay] Slow: {frames} frames in {seconds:.1} s ({fps:.0} fps)");
    }
}

#[tauri::command]
pub fn drag(bridge: Shared<'_>, what: String, dx: f64, dy: f64) {
    bridge.drag(&what, dx, dy);
}

#[tauri::command]
pub fn button(app: AppHandle, bridge: Shared<'_>, id: String) {
    let Some(overlay) = bridge.overlay.get() else {
        return;
    };
    println!("[Tauri] Pressed {}", stata_client::printable(&id));
    let shown = {
        let s = lock(&overlay.state);
        match &s.phase {
            Phase::Done { item, .. } => Some((s.generation, item.clone())),
            _ => None,
        }
    };
    {
        let mut ui = lock(&bridge.ui);
        let ui = &mut *ui;
        let settings = &mut ui.settings;
        match id.as_str() {
            "book" => {
                if let Some((_, item)) = &shown {
                    ui.local.wiki ^= true;
                    if ui.local.wiki {
                        settings.pick_base_of(item);
                    }
                }
            }
            "minus" => settings.change_font_scale(-FONT_SCALE_STEP),
            "plus" => settings.change_font_scale(FONT_SCALE_STEP),
            picked if picked.starts_with("skin:") => {
                if settings.pick_skin(&picked["skin:".len()..]) {
                    settings.save();
                }
            }
            "egg" => {
                let generation = lock(&overlay.state).generation;
                if ui.local.find_mooamp(generation, settings) {
                    settings.save();
                }
            }
            "payable" => {
                settings.payable ^= true;
                settings.save();
            }
            "verbose" => {
                settings.verbose ^= true;
                settings.save();
            }
            "fixed" => ui.toggle_fixed(),
            "copy_tooltip" => {
                settings.copy_with_tooltip ^= true;
                settings.save();
            }
            "tz_notify" | "tz_favs_only" => {
                if id == "tz_notify" {
                    settings.tz_notify ^= true;
                } else {
                    settings.tz_favs_only ^= true;
                }
                overlay.set_tz_toasts(TzToasts {
                    notify: settings.tz_notify,
                    favs_only: settings.tz_favs_only,
                });
                settings.save();
            }
            "tz_sound" => {
                settings.tz_sound ^= true;
                settings.save();
            }
            "tz_footer" => {
                settings.tz_footer ^= true;
                settings.save();
            }
            "copy" => {
                let beside = settings.copy_with_tooltip && !settings.fixed_position;
                let tooltip = match &lock(&overlay.state).phase {
                    Phase::Done { anchor, .. } if beside => Some(*anchor),
                    _ => None,
                };
                copy_picture(&app, &ui.win.label, tooltip);
            }
            "sold" | "open" => {
                if id == "sold" {
                    settings.show_sold ^= true;
                } else {
                    settings.show_open ^= true;
                }
                settings.save();
            }
            "list" => {
                if let Some((generation, item)) = &shown {
                    overlay.list(*generation, item);
                }
            }
            "report" | "report_cancel" => {
                if let Some((generation, _)) = &shown {
                    overlay.report_dialog(*generation, id == "report");
                }
            }
            "report_send" => {
                if let Some((generation, item)) = &shown {
                    overlay.send_report(*generation, item);
                }
            }
            "report_clear" => {
                if let Some((generation, _)) = &shown {
                    overlay.set_report_note(*generation, "");
                }
            }
            "report_paste" => {
                if let Some((generation, _)) = &shown {
                    paste_note(overlay.clone(), *generation);
                }
            }
            "auto_reports" => {
                settings.auto_reports ^= true;
                overlay.set_auto_reports(settings.auto_reports);
                settings.save();
            }
            "pin" => {
                settings.pinned ^= true;
                settings.save();
            }
            "close" => overlay.hide(),
            "pair" => overlay.sign_in(),
            "copycode" => {
                if let Some(code) = overlay.pairing_code() {
                    copy_code(code);
                }
            }
            "stata" => overlay.open_stata(),
            "update_download" => crate::update::download(overlay.site()),
            "update_dismiss" => ui.update.dismiss(),
            _ => println!("[Tauri] Unknown button '{}'", stata_client::printable(&id)),
        }
    }
    bridge.changed();
}

fn copy_picture(app: &AppHandle, label: &str, tooltip: Option<Bbox>) {
    let Some(panel) = panel_rect(app, label) else {
        println!("[Copy] Error: the panel's window is gone");
        return;
    };
    let what = if tooltip.is_some() { "tooltip and panel" } else { "panel" };
    std::thread::spawn(move || match picture(panel, tooltip) {
        Ok((w, h)) => println!("[Copy] {w}x{h} to the clipboard ({what})"),
        Err(e) => println!("[Copy] Error: {e}"),
    });
}

fn paste_note(overlay: bazar_core::panel::Overlay, generation: u64) {
    std::thread::spawn(move || match arboard::Clipboard::new().and_then(|mut c| c.get_text()) {
        Ok(text) => overlay.set_report_note(generation, &text),
        Err(e) => println!("[Stata] Paste error: {e}"),
    });
}

fn copy_code(code: String) {
    std::thread::spawn(move || match arboard::Clipboard::new().and_then(|mut c| c.set_text(code)) {
        Ok(()) => println!("[Stata] Pairing code copied"),
        Err(e) => println!("[Stata] Copy error: {e}"),
    });
}

fn panel_rect(app: &AppHandle, label: &str) -> Option<PxRect> {
    let hwnd = app.get_webview_window(label)?.hwnd().ok()?;
    Some(window::outer_rect(Hwnd(hwnd.0 as isize)))
}

fn picture(panel: PxRect, tooltip: Option<Bbox>) -> Result<(usize, usize), Box<dyn Error>> {
    let mut shot = bazar_core::capture::shoot()?;
    if let Some(hdr) = &shot.hdr {
        hdr.sdr_window(&mut shot.screen, (panel.x, panel.y, panel.w, panel.h));
    }
    let shot = shot.screen;
    let (sw, sh) = (shot.width() as i32, shot.height() as i32);
    let rect = picture_rect(panel, tooltip, (sw, sh)).ok_or("the panel is off the screen")?;
    let (w, h) = (rect.w as usize, rect.h as usize);
    let image = arboard::ImageData {
        width: w,
        height: h,
        bytes: crop(shot.as_raw(), shot.width() as usize * 4, rect).into(),
    };
    arboard::Clipboard::new()?.set_image(image)?;
    Ok((w, h))
}

fn picture_rect(panel: PxRect, tooltip: Option<Bbox>, (sw, sh): (i32, i32)) -> Option<PxRect> {
    let (mut left, mut top) = (panel.x, panel.y);
    let (mut right, mut bottom) = (panel.x + panel.w, panel.y + panel.h);
    if let Some((x, y, w, h)) = tooltip {
        let (x, y) = (x as i32, y as i32);
        left = left.min(x);
        top = top.min(y);
        right = right.max(x + w as i32);
        bottom = bottom.max(y + h as i32);
    }
    let (left, top) = (left.max(0), top.max(0));
    let (right, bottom) = (right.min(sw), bottom.min(sh));
    (right > left && bottom > top).then_some(PxRect {
        x: left,
        y: top,
        w: right - left,
        h: bottom - top,
    })
}

fn crop(pixels: &[u8], stride: usize, rect: PxRect) -> Vec<u8> {
    let row = rect.w as usize * 4;
    let mut out = Vec::with_capacity(row * rect.h as usize);
    for y in rect.y as usize..(rect.y + rect.h) as usize {
        let at = y * stride + rect.x as usize * 4;
        out.extend_from_slice(&pixels[at..at + row]);
    }
    out
}

#[tauri::command]
pub fn fold(bridge: Shared<'_>, section: Section) {
    println!("[Tauri] Folded {section:?}");
    lock(&bridge.ui).settings.toggle_fold(section);
    bridge.changed();
}

#[tauri::command]
pub fn wiki(bridge: Shared<'_>, what: String, index: usize) {
    println!("[Tauri] Pressed wiki {} {index}", stata_client::printable(&what));
    {
        let mut ui = lock(&bridge.ui);
        let ui = &mut *ui;
        let settings = &mut ui.settings;
        let topic = wiki::TOPICS.get(settings.wiki_topic).copied();
        match what.as_str() {
            "topic" if index < wiki::TOPICS.len() => {
                settings.wiki_topic = index;
                settings.save();
            }
            "page" if topic.is_some_and(|t| index < t.pages().len()) => {
                settings.wiki_page = index;
                settings.save();
            }
            "class" => {
                let known = match (topic, wiki::CLASSES.get(index)) {
                    (Some(wiki::Topic::Breakpoints(stat)), Some(class)) => {
                        !class.tables(stat).is_empty()
                    }
                    _ => false,
                };
                if known {
                    settings.wiki_class = index;
                    settings.save();
                }
            }
            "picker" => ui.local.picking_base ^= true,
            "close" => ui.local.picking_base = false,
            "base" => {
                ui.local.picking_base = false;
                settings.set_base(index);
            }
            "band" => {
                let base = wiki::SOCKET_BASES.get(settings.wiki_base);
                if base.is_some_and(|b| b.drops_in(index)) {
                    settings.wiki_band = index;
                    settings.save();
                }
            }
            _ => println!("[Tauri] Unknown wiki press '{}' {index}", stata_client::printable(&what)),
        }
    }
    bridge.changed();
}

#[tauri::command]
pub fn log(msg: String) {
    println!("[Page] {}", stata_client::printable(&msg));
}

#[tauri::command]
pub fn clicked(what: String) {
    crate::focus::clicked(&what);
}
