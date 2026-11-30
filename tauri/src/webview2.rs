use crate::message_box;
use std::fmt;
use std::hash::{BuildHasher, RandomState};
use std::io::Write;
use std::process::Command;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::GetAvailableCoreWebView2BrowserVersionString;
use webview2_com::take_pwstr;
use windows_core::{PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows_sys::Win32::UI::Controls::{
    TASKDIALOGCONFIG, TDCBF_CANCEL_BUTTON, TDF_CALLBACK_TIMER, TDF_SHOW_MARQUEE_PROGRESS_BAR,
    TDM_CLICK_BUTTON, TDM_SET_PROGRESS_BAR_MARQUEE, TDN_CREATED, TDN_TIMER,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SendMessageW, IDCANCEL, IDYES, MB_ICONERROR, MB_ICONQUESTION, MB_ICONWARNING,
    MB_YESNO,
};

const BOOTSTRAPPER: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";
const MANUAL: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const SETTLE: Duration = Duration::from_secs(10);

pub fn ensure() -> bool {
    if let Some(version) = installed(false) {
        eprintln!("[Tauri] WebView2 Runtime {version}");
        return true;
    }
    eprintln!("[Tauri] The WebView2 Runtime isn't installed: asking to install it");
    let ask = "Stata.gg Overlay needs the Microsoft Edge WebView2 Runtime to draw its panel, and it \
               isn't installed on this PC.\n\n\
               Install it now? Microsoft's installer is downloaded from microsoft.com (internet \
               needed) and installs it, in about 2 minutes; Windows may ask for permission. The \
               overlay starts when it's done.";
    let declined = || {
        let why = format!(
            "Stata.gg Overlay can't start without the Microsoft Edge WebView2 Runtime. Install it \
             from Microsoft's page, then start the overlay again:\n\n{MANUAL}"
        );
        message_box(&why, MB_ICONWARNING);
        false
    };
    if message_box(ask, MB_YESNO | MB_ICONQUESTION) != IDYES {
        eprintln!("[Tauri] WebView2: the install was declined");
        return declined();
    }
    let failed = match install() {
        Ok(version) => {
            eprintln!("[Tauri] WebView2 Runtime {version} installed");
            return true;
        }
        Err(failed) => failed,
    };
    eprintln!("[Tauri] WebView2 wasn't installed: {failed}");
    let why = match failed {
        Failed::Cancelled => return declined(),
        Failed::Before(why) => format!("The WebView2 Runtime couldn't be installed ({why})."),
        Failed::Ran(code) => format!(
            "The WebView2 Runtime couldn't be installed. Microsoft's installer ended with exit \
             code {code:#010x}, and WebView2 still isn't found.\n\n\
             The likely causes, most likely first: not enough free disk space (installing needs \
             about 2 GB free on C:), or a Windows that had Edge and WebView2 removed and blocks \
             installing them again."
        ),
    };
    let why = format!(
        "{why} Install it from Microsoft's page, then start the overlay again:\n\n{MANUAL}"
    );
    message_box(&why, MB_ICONERROR);
    false
}

pub fn present() -> bool {
    installed(false).is_some()
}

enum Failed {
    Cancelled,
    Before(String),
    Ran(u32),
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Failed::Cancelled => f.write_str("the download was cancelled"),
            Failed::Before(why) => f.write_str(why),
            Failed::Ran(code) => write!(f, "not found after the installer's exit code {code:#010x}"),
        }
    }
}

fn installed(quiet: bool) -> Option<String> {
    let mut version = PWSTR::null();
    let asked = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) };
    let version = if version.is_null() { String::new() } else { take_pwstr(version) };
    match asked {
        Ok(()) if !version.is_empty() => Some(version),
        Ok(()) => None,
        Err(e) => {
            if !quiet {
                eprintln!("[Tauri] WebView2's loader found no runtime: {e}");
            }
            None
        }
    }
}

fn settled() -> Option<String> {
    let until = Instant::now() + SETTLE;
    while Instant::now() < until {
        if let Some(version) = installed(true) {
            return Some(version);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    installed(false)
}

fn install() -> Result<String, Failed> {
    eprintln!("[Tauri] WebView2: downloading Microsoft's installer");
    let bytes = download_shown()?;
    let exe = setup_path();
    eprintln!("[Tauri] WebView2: saving Microsoft's installer to {}", exe.display());
    let saved = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&exe)
        .and_then(|mut file| file.write_all(&bytes));
    if let Err(e) = saved {
        let _ = std::fs::remove_file(&exe);
        return Err(Failed::Before(format!("the installer couldn't be saved: {e}")));
    }
    eprintln!("[Tauri] WebView2: running the installer");
    let ran = Command::new(&exe).arg("/install").status();
    let _ = std::fs::remove_file(&exe);
    let status = ran.map_err(|e| Failed::Before(format!("the installer didn't start: {e}")))?;
    let code = status.code().unwrap_or(-1) as u32;
    eprintln!("[Tauri] WebView2: the installer exited with exit code {code:#010x}");
    settled().ok_or(Failed::Ran(code))
}

fn setup_path() -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let random = RandomState::new().hash_one((std::process::id(), nanos));
    std::env::temp_dir().join(format!("stata-webview2-{random:016x}.exe"))
}

fn download_shown() -> Result<Vec<u8>, Failed> {
    let worker = std::thread::spawn(download);
    match show_while(&worker) {
        Some(false) => return Err(Failed::Cancelled),
        Some(true) => {}
        None => eprintln!("[Tauri] WebView2: no TaskDialog, downloading without a window"),
    }
    let downloaded = worker.join().unwrap_or_else(|_| Err("it stopped".to_string()));
    downloaded.map_err(|why| Failed::Before(format!("the download failed: {why}")))
}

type TaskDialogIndirect = unsafe extern "system" fn(
    *const TASKDIALOGCONFIG,
    *mut i32,
    *mut i32,
    *mut windows_sys::core::BOOL,
) -> windows_sys::core::HRESULT;

fn show_while(worker: &JoinHandle<Result<Vec<u8>, String>>) -> Option<bool> {
    let library = crate::wide("comctl32.dll");
    let task_dialog: TaskDialogIndirect = unsafe {
        let module = LoadLibraryW(library.as_ptr());
        if module.is_null() {
            return None;
        }
        let found = GetProcAddress(module, c"TaskDialogIndirect".as_ptr().cast())?;
        std::mem::transmute::<unsafe extern "system" fn() -> isize, TaskDialogIndirect>(found)
    };
    let title = crate::wide("Stata.gg Overlay");
    let instruction = crate::wide("Downloading Microsoft's WebView2 installer...");
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        dwFlags: TDF_SHOW_MARQUEE_PROGRESS_BAR | TDF_CALLBACK_TIMER,
        dwCommonButtons: TDCBF_CANCEL_BUTTON,
        pszWindowTitle: title.as_ptr(),
        pszMainInstruction: instruction.as_ptr(),
        pfCallback: Some(on_download_dialog),
        lpCallbackData: worker as *const JoinHandle<_> as isize,
        ..Default::default()
    };
    let shown = unsafe {
        task_dialog(&config, std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
    };
    if shown != S_OK {
        eprintln!("[Tauri] WebView2: the download's window failed ({shown:#010x})");
        return None;
    }
    Some(worker.is_finished())
}

unsafe extern "system" fn on_download_dialog(
    hwnd: HWND,
    msg: u32,
    _wparam: WPARAM,
    _lparam: LPARAM,
    data: isize,
) -> windows_sys::core::HRESULT {
    match msg as i32 {
        TDN_CREATED => {
            unsafe { SendMessageW(hwnd, TDM_SET_PROGRESS_BAR_MARQUEE as u32, 1, 0) };
        }
        TDN_TIMER => {
            let worker = unsafe { &*(data as *const JoinHandle<Result<Vec<u8>, String>>) };
            if worker.is_finished() {
                unsafe { PostMessageW(hwnd, TDM_CLICK_BUTTON as u32, IDCANCEL as usize, 0) };
            }
        }
        _ => {}
    }
    S_OK
}

fn download() -> Result<Vec<u8>, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let bytes = runtime.block_on(async {
        let client = reqwest::Client::builder().https_only(true).timeout(DOWNLOAD_TIMEOUT).build()?;
        client.get(BOOTSTRAPPER).send().await?.error_for_status()?.bytes().await
    });
    bytes.map(|bytes| bytes.to_vec()).map_err(|e| {
        eprintln!("[Tauri] WebView2: the download's error: {e} ({})", innermost(&e));
        describe(&e)
    })
}

fn describe(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "Microsoft's download server didn't answer in time".to_string()
    } else if e.is_connect() {
        "no connection to Microsoft's download server".to_string()
    } else if let Some(status) = e.status() {
        format!("Microsoft's download server answered {status}")
    } else if e.is_body() || e.is_request() {
        "the connection to Microsoft's download server broke off".to_string()
    } else {
        innermost(e)
    }
}

fn innermost(e: &reqwest::Error) -> String {
    let mut e: &dyn std::error::Error = e;
    while let Some(source) = e.source() {
        e = source;
    }
    e.to_string()
}
