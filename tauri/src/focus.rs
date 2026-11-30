use crate::window::Hwnd;
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::sync::{Mutex, Once};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{CloseHandle, HWND};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
    QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EVENT_SYSTEM_FOREGROUND, GetClassNameW, GetForegroundWindow, GetWindowThreadProcessId,
    InternalGetWindowText, WINEVENT_OUTOFCONTEXT,
};

const AFTER_CLICK: Duration = Duration::from_secs(2);
const BEFORE_CLICK: Duration = Duration::from_millis(250);

static FOREGROUND: AtomicIsize = AtomicIsize::new(0);
static LAST_CLICK: Mutex<Option<(Instant, String)>> = Mutex::new(None);
static LAST_CHANGE: Mutex<Option<(Instant, isize, isize)>> = Mutex::new(None);
static HOOK: Once = Once::new();

pub fn watch() {
    HOOK.call_once(|| unsafe {
        FOREGROUND.store(GetForegroundWindow() as isize, Relaxed);
        let hook = SetWinEventHook(
            EVENT_SYSTEM_FOREGROUND,
            EVENT_SYSTEM_FOREGROUND,
            std::ptr::null_mut(),
            Some(foreground_changed),
            0,
            0,
            WINEVENT_OUTOFCONTEXT,
        );
        if hook.is_null() {
            println!("[Focus] the foreground hook wasn't set; a foreground change isn't logged");
        }
    });
}

pub fn clicked(what: &str) {
    let what = stata_client::printable(what);
    let mut click = LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner());
    let change = *LAST_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let before = change.filter(|&(at, _, _)| at.elapsed() < BEFORE_CLICK);
    if let Some((at, from, to)) = before {
        println!(
            "[Focus] the foreground left {} for {} {} ms before the click on {what}",
            describe(from as HWND),
            describe(to as HWND),
            at.elapsed().as_millis()
        );
        *click = None;
    } else {
        *click = Some((Instant::now(), what));
    }
}

pub fn settle(hwnd: Hwnd) {
    unsafe { SetActiveWindow(hwnd.0 as HWND) };
}

fn is_ours(hwnd: HWND) -> bool {
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    !hwnd.is_null() && pid == unsafe { GetCurrentProcessId() }
}

fn counts(from: isize, to: isize) -> bool {
    from != to && !is_ours(from as HWND)
}

unsafe extern "system" fn foreground_changed(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    let to = hwnd as isize;
    let from = FOREGROUND.swap(to, Relaxed);
    let mut click = LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner());
    let mut change = LAST_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    if !counts(from, to) {
        return;
    }
    *change = Some((Instant::now(), from, to));
    let after = click
        .as_ref()
        .filter(|(at, _)| at.elapsed() < AFTER_CLICK)
        .map(|(at, what)| (at.elapsed(), what.clone()));
    if let Some((ago, what)) = after {
        *click = None;
        println!(
            "[Focus] the foreground left {} for {} {} ms after the click on {what}",
            describe(from as HWND),
            describe(hwnd),
            ago.as_millis()
        );
    }
}

fn describe(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return "none".into();
    }
    let mut buf = [0u16; 256];
    let class = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let class = String::from_utf16_lossy(&buf[..class.max(0) as usize]);
    let title = unsafe { InternalGetWindowText(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    let title = String::from_utf16_lossy(&buf[..title.max(0) as usize]);
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let printable = stata_client::printable;
    format!(
        "{:#x} [{}] \"{}\" {}",
        hwnd as isize,
        printable(&class),
        printable(&title),
        printable(&exe(pid))
    )
}

fn exe(pid: u32) -> String {
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return format!("pid {pid}");
        }
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return format!("pid {pid}");
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        path.rsplit('\\').next().unwrap_or(&path).to_string()
    }
}
