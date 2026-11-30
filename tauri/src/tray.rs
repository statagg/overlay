use crate::bridge::Bridge;
use crate::log;
use crate::viewer;
use bazar_core::realm::{self, Realm};
use std::sync::{Arc, Mutex};
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager};
use windows_sys::Win32::System::Registry::{
    HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ, RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW,
};
use windows_sys::Win32::UI::Shell::{NIF_INFO, NIIF_USER, NIM_MODIFY, NOTIFYICONDATAW, Shell_NotifyIconW};

const TOOLTIP_MAX: usize = 127;
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Stata.gg Overlay";
const SHOWN_SETTING: &str = "first_start_shown";
const ICON_IDS: std::ops::RangeInclusive<u32> = 1..=16;

struct Tray {
    icon: TrayIcon,
    pause: CheckMenuItem<tauri::Wry>,
    realms: Vec<(Realm, CheckMenuItem<tauri::Wry>)>,
    autostart: Option<CheckMenuItem<tauri::Wry>>,
    unpair: Option<MenuItem<tauri::Wry>>,
    status: Mutex<String>,
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    let separator = || PredefinedMenuItem::separator(app);
    let menu = Menu::new(app)?;
    menu.append(&MenuItem::with_id(app, "settings", "Settings...", true, None::<&str>)?)?;
    let picked = realm::current();
    let realm_menu = Submenu::with_id(app, "realm", "Realm", true)?;
    let mut realms = Vec::new();
    for r in Realm::ALL {
        let id = format!("realm-{}", r.key());
        let item = CheckMenuItem::with_id(app, id, r.label(), true, r == picked, None::<&str>)?;
        realm_menu.append(&item)?;
        realms.push((r, item));
    }
    menu.append(&realm_menu)?;
    menu.append(&separator()?)?;
    let pause = CheckMenuItem::with_id(app, "pause", "Pause hotkeys", true, false, None::<&str>)?;
    menu.append(&pause)?;
    let autostart = if cfg!(debug_assertions) {
        None
    } else {
        let item = CheckMenuItem::with_id(
            app,
            "autostart",
            "Start with Windows",
            true,
            starts_with_windows(),
            None::<&str>,
        )?;
        menu.append(&item)?;
        Some(item)
    };
    menu.append(&separator()?)?;
    let unpair = {
        let troubleshooting = Submenu::with_id(app, "troubleshooting", "Troubleshooting", true)?;
        troubleshooting.append(&MenuItem::with_id(app, "debug", "Debug log", true, None::<&str>)?)?;
        troubleshooting.append(&MenuItem::with_id(app, "logs", "Open logs folder", true, None::<&str>)?)?;
        let remove = MenuItem::with_id(app, "unpair", "Remove pairing", false, None::<&str>)?;
        troubleshooting.append(&remove)?;
        troubleshooting.append(&MenuItem::with_id(app, "restart", "Restart", true, None::<&str>)?)?;
        menu.append(&troubleshooting)?;
        menu.append(&MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?)?;
        Some(remove)
    };

    let mut builder = TrayIconBuilder::with_id("bazar")
        .tooltip("Stata.gg Overlay: loading...")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| menu_event(app, event.id().as_ref()))
        .on_tray_icon_event(|icon, event| match event {
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } => {
                viewer::open(viewer::Tab::Settings);
            }
            TrayIconEvent::Enter { .. } => {
                check_realm(icon.app_handle(), realm::current());
                check_paired(icon.app_handle());
            }
            _ => {}
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    let icon = builder.build(app)?;
    app.manage(Tray {
        icon,
        pause,
        realms,
        autostart,
        unpair,
        status: Mutex::new("loading...".into()),
    });
    Ok(())
}

pub fn status(app: &AppHandle, text: &str) {
    if let Some(tray) = app.try_state::<Tray>() {
        *crate::bridge::lock(&tray.status) = text.to_string();
        show_status(&tray);
    }
}

pub fn first_start(app: &AppHandle) {
    let path = bazar_core::hotkeys::settings_path();
    if path.as_deref().is_some_and(was_shown) {
        return;
    }
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    let key = bazar_core::hotkeys::label(bazar_core::hotkeys::Action::Evaluate);
    let text = format!("Hover over an item in the game and press {key}.");
    if let Err(e) = balloon(&tray.icon, "Stata.gg Overlay is running", &text) {
        eprintln!("[Tauri] The first start's notification wasn't shown: {e}");
        return;
    }
    println!("[Tauri] First start: the notification was shown");
    match path {
        Some(path) => {
            if let Err(e) = bazar_core::captures::save_value(&path, SHOWN_SETTING, serde_json::Value::Bool(true)) {
                eprintln!("[Tauri] That the first start's notification was shown isn't saved: {e}");
            }
        }
        None => eprintln!("[Tauri] No APPDATA folder: the first start's notification shows again next time"),
    }
}

fn was_shown(path: &std::path::Path) -> bool {
    let text = bazar_core::read_small(path, bazar_core::hotkeys::SETTINGS_MAX);
    text.is_some_and(|text| shown_in(&text))
}

fn shown_in(text: &[u8]) -> bool {
    let object = std::str::from_utf8(text).ok().and_then(|text| bazar_core::hotkeys::settings_object(text).ok());
    object.and_then(|object| object.get(SHOWN_SETTING)?.as_bool()) == Some(true)
}

fn balloon(icon: &TrayIcon, title: &str, text: &str) -> Result<(), String> {
    let hwnd = icon
        .with_inner_tray_icon(|inner| inner.window_handle() as isize)
        .map_err(|e| e.to_string())?;
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = hwnd as _;
    data.uFlags = NIF_INFO;
    data.dwInfoFlags = NIIF_USER;
    fill(&mut data.szInfoTitle, title);
    fill(&mut data.szInfo, text);
    for id in ICON_IDS {
        data.uID = id;
        if unsafe { Shell_NotifyIconW(NIM_MODIFY, &data) } != 0 {
            return Ok(());
        }
    }
    Err("the shell knows no icon of ours on tray-icon's window".into())
}

fn fill(field: &mut [u16], text: &str) {
    let units: Vec<u16> = text.encode_utf16().take(field.len() - 1).collect();
    field[..units.len()].copy_from_slice(&units);
    field[units.len()] = 0;
}

fn show_status(tray: &Tray) {
    let status = crate::bridge::lock(&tray.status).clone();
    let paused = tray.pause.is_checked().unwrap_or(false);
    let text = format!("Stata.gg Overlay: {status}{}", if paused { "; hotkeys paused" } else { "" });
    let text: String = text.chars().take(TOOLTIP_MAX).collect();
    let _ = tray.icon.set_tooltip(Some(text));
}

fn menu_event(app: &AppHandle, id: &str) {
    match id {
        "debug" => viewer::open(viewer::Tab::Log),
        "settings" => viewer::open(viewer::Tab::Settings),
        "logs" => viewer::open_folder(log::LOG_DIR),
        "pause" => {
            let paused = checked(app, id);
            bazar_core::app::pause_hotkeys(paused);
            println!("[Tauri] Hotkeys {}", if paused { "paused" } else { "on again" });
            if let Some(tray) = app.try_state::<Tray>() {
                show_status(&tray);
            }
        }
        "autostart" => {
            let on = checked(app, id);
            match set_start_with_windows(on) {
                Ok(()) => println!("[Tauri] Start with Windows: {}", if on { "on" } else { "off" }),
                Err(e) => eprintln!("[Tauri] Start with Windows not changed: {e}"),
            }
        }
        "unpair" => remove_pairing(app),
        "restart" => restart(app),
        "quit" => app.exit(0),
        _ => {
            if let Some(picked) = id.strip_prefix("realm-").and_then(Realm::from_key) {
                pick_realm(app, picked);
            }
        }
    }
}

fn pick_realm(app: &AppHandle, picked: Realm) {
    realm::set(picked);
    check_realm(app, picked);
    match bazar_core::hotkeys::settings_path() {
        Some(path) => match realm::save_setting(&path, picked) {
            Ok(()) => println!("[Tauri] Realm: {}", picked.label()),
            Err(e) => eprintln!("[Tauri] Realm {} not saved: {e}", picked.label()),
        },
        None => eprintln!("[Tauri] Realm {}: no APPDATA folder to save it in", picked.label()),
    }
}

fn check_realm(app: &AppHandle, picked: Realm) {
    if let Some(tray) = app.try_state::<Tray>() {
        for (r, item) in &tray.realms {
            let _ = item.set_checked(*r == picked);
        }
    }
}

fn checked(app: &AppHandle, id: &str) -> bool {
    let Some(tray) = app.try_state::<Tray>() else {
        return false;
    };
    let item = if id == "pause" { Some(&tray.pause) } else { tray.autostart.as_ref() };
    item.is_some_and(|item| item.is_checked().unwrap_or(false))
}

fn check_paired(app: &AppHandle) {
    let Some(tray) = app.try_state::<Tray>() else {
        return;
    };
    let Some(item) = &tray.unpair else {
        return;
    };
    let paired = app
        .state::<Arc<Bridge>>()
        .overlay
        .get()
        .is_some_and(|overlay| overlay.paired());
    let _ = item.set_enabled(paired);
}

fn remove_pairing(app: &AppHandle) {
    let bridge = app.state::<Arc<Bridge>>();
    let Some(overlay) = bridge.overlay.get() else {
        return;
    };
    overlay.remove_pairing();
    println!("[Tauri] Pairing removed from the tray");
}

fn restart(app: &AppHandle) {
    let spawned = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env(crate::RESTART_VAR, "1")
            .env_remove(crate::crash::RESTARTS_VAR)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
    });
    match spawned {
        Ok(_) => {
            println!("[Tauri] Restarting");
            app.exit(0);
        }
        Err(e) => eprintln!("[Tauri] Restart failed: {e}"),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn run_value(name: &str) -> Option<String> {
    let mut buf = [0u16; 1024];
    let mut size = (buf.len() * 2) as u32;
    let (key, value) = (wide(RUN_KEY), wide(name));
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    if found != 0 {
        return None;
    }
    let len = (size as usize / 2).saturating_sub(1);
    Some(String::from_utf16_lossy(&buf[..len]))
}

fn starts_with_windows() -> bool {
    let Some(set) = run_value(RUN_VALUE) else {
        return false;
    };
    std::env::current_exe().is_ok_and(|exe| {
        set.trim_matches('"').eq_ignore_ascii_case(&exe.to_string_lossy())
    })
}

fn set_start_with_windows(on: bool) -> Result<(), String> {
    let (key, value) = (wide(RUN_KEY), wide(RUN_VALUE));
    let code = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let data = wide(&format!("\"{}\"", exe.display()));
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                value.as_ptr(),
                REG_SZ,
                data.as_ptr().cast(),
                (data.len() * 2) as u32,
            )
        }
    } else {
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), value.as_ptr()) }
    };
    match code {
        0 => {}
        2 if !on => {}
        code => return Err(format!("registry error {code}")),
    }
    Ok(())
}
