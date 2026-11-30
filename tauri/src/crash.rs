use crate::bridge::{Bridge, lock};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED,
    COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE,
    ICoreWebView2ProcessFailedEventArgs, ICoreWebView2ProcessFailedEventArgs2,
};
use webview2_com::ProcessFailedEventHandler;
use windows_core::Interface;

pub(crate) const RESTARTS_VAR: &str = "BAZAR_TAURI_RESTARTS";
const MAX_RESTARTS: u32 = 3;
const SETTLED: Duration = Duration::from_secs(60);
const MAX_REBUILDS: usize = 3;
const REPORT_DELAY: Duration = Duration::from_secs(3);
const WATSON_MAX: u64 = 1024 * 1024;

static STARTED: OnceLock<Instant> = OnceLock::new();
static FAILURES: Mutex<Vec<Instant>> = Mutex::new(Vec::new());
static RECOVERING: Mutex<Option<Instant>> = Mutex::new(None);

pub struct Recovery {
    pub name: &'static str,
    pub process: &'static str,
    pub restarts_var: &'static str,
    pub rebuild: fn(&AppHandle) -> tauri::Result<String>,
    pub say: fn(&AppHandle, &str, bool),
    pub before_restart: fn(&mut Command),
    pub gave_up: fn(&AppHandle),
    pub data_dir: fn(&AppHandle) -> PathBuf,
}

pub static PANEL: Recovery = Recovery {
    name: "panel",
    process: "overlay",
    restarts_var: RESTARTS_VAR,
    rebuild,
    say: |_, line, error| {
        if error {
            eprintln!("[Tauri] {line}");
        } else {
            println!("[Tauri] {line}");
        }
    },
    before_restart: |command| {
        command.env(crate::RESTART_VAR, "1");
    },
    gave_up: |_| {},
    data_dir: |app| {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default();
        local.join(&app.config().identifier)
    },
};

pub fn since_failure() -> Option<Duration> {
    lock(&RECOVERING).take().map(|at| at.elapsed())
}

pub fn after_restart(app: &AppHandle, recovery: &'static Recovery) {
    STARTED.get_or_init(Instant::now);
    if restarts_so_far(recovery) > 0 {
        last_crash(app, recovery, "Restarted");
    }
}

pub fn watch(win: &WebviewWindow, recovery: &'static Recovery) {
    let app = win.app_handle().clone();
    let say = recovery.say;
    let watching = app.clone();
    let watched = win.with_webview(move |webview| unsafe {
        let core = match webview.controller().CoreWebView2() {
            Ok(core) => core,
            Err(e) => return say(&app, &format!("WebView2 not watched for crashes: {e}"), true),
        };
        let failed = app.clone();
        let handler = ProcessFailedEventHandler::create(Box::new(move |sender, args| {
            let app = &failed;
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            args.ProcessFailedKind(&mut kind)?;
            say(app, &format!("WebView2's {} ({})", kind_text(kind), details(&args)), false);
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                *lock(&RECOVERING) = Some(Instant::now());
                let app = app.clone();
                std::thread::spawn(move || {
                    let main = app.clone();
                    if app.run_on_main_thread(move || browser_exited(&main, recovery)).is_err() {
                        say(&app, "The window can't be made again: the event loop is gone", true);
                    }
                });
            } else if (kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED
                || kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE)
                && let Some(core) = sender
            {
                say(app, "The page reloaded", false);
                core.Reload()?;
            }
            Ok(())
        }));
        let mut token = 0;
        if let Err(e) = core.add_ProcessFailed(&handler, &mut token) {
            say(&app, &format!("WebView2 not watched for crashes: {e}"), true);
        }
    });
    if let Err(e) = watched {
        say(&watching, &format!("WebView2 not watched for crashes: {e}"), true);
    }
}

fn browser_exited(app: &AppHandle, recovery: &'static Recovery) {
    let say = recovery.say;
    let failures = {
        let mut failures = lock(&FAILURES);
        failures.retain(|at| at.elapsed() < SETTLED);
        failures.push(Instant::now());
        failures.len()
    };
    if failures >= MAX_REBUILDS {
        say(app, &format!("WebView2's browser process died {failures} times within a minute"), false);
    } else {
        let started = Instant::now();
        match (recovery.rebuild)(app) {
            Ok(label) => {
                say(
                    app,
                    &format!(
                        "The {}'s window made again ({label}, {} ms)",
                        recovery.name,
                        started.elapsed().as_millis()
                    ),
                    false,
                );
                let app = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(REPORT_DELAY);
                    last_crash(&app, recovery, "Made again");
                });
                return;
            }
            Err(e) => say(app, &format!("The {}'s window couldn't be made again: {e}", recovery.name), true),
        }
    }
    let ran = STARTED.get().map_or(Duration::ZERO, |at| at.elapsed());
    restart(app, recovery, if ran > SETTLED { 0 } else { restarts_so_far(recovery) });
}

fn rebuild(app: &AppHandle) -> tauri::Result<String> {
    let bridge = app.state::<Arc<Bridge>>().inner().clone();
    let old = lock(&bridge.ui).win.label.clone();
    let mut config = (app.config().app.windows.first().cloned())
        .ok_or_else(|| tauri::Error::WindowNotFound)?;
    let n = old.strip_prefix("main-").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0) + 1;
    config.label = format!("main-{n}");
    let win = WebviewWindowBuilder::from_config(app, &config)?.build()?;
    let hwnd = crate::prepare(&win)?;
    bridge.swap_window(config.label.clone(), hwnd, win.scale_factor().unwrap_or(1.0));
    if let Some(dead) = app.get_webview_window(&old)
        && let Err(e) = dead.destroy()
    {
        eprintln!("[Tauri] The dead window wasn't destroyed: {e}");
    }
    Ok(config.label)
}

fn restarts_so_far(recovery: &Recovery) -> u32 {
    (std::env::var(recovery.restarts_var).ok()).and_then(|n| n.parse().ok()).unwrap_or(0)
}

fn restart(app: &AppHandle, recovery: &Recovery, restarts: u32) {
    let (say, name, process) = (recovery.say, recovery.name, recovery.process);
    if restarts >= MAX_RESTARTS {
        say(
            app,
            &format!(
                "The {name} can't draw any more and {MAX_RESTARTS} restarts didn't help: \
                 not restarted. Crash reports in {}",
                crashpad(app, recovery).display()
            ),
            false,
        );
        return (recovery.gave_up)(app);
    }
    say(
        app,
        &format!("The {name} can't draw any more: the {process} restarts ({} of {MAX_RESTARTS})", restarts + 1),
        false,
    );
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = Command::new(exe);
        command
            .args(std::env::args_os().skip(1))
            .env(recovery.restarts_var, (restarts + 1).to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        (recovery.before_restart)(&mut command);
        command.spawn()
    });
    match spawned {
        Ok(_) => app.exit(0),
        Err(e) => {
            say(app, &format!("Restart failed: {e}"), true);
            (recovery.gave_up)(app);
        }
    }
}

fn last_crash(app: &AppHandle, recovery: &Recovery, done: &str) {
    let dir = crashpad(app, recovery);
    let newest_dump = (std::fs::read_dir(dir.join("reports")).into_iter().flatten().flatten())
        .filter_map(|entry| entry.metadata().ok()?.modified().ok())
        .max();
    if !newest_dump.is_some_and(|at| at.elapsed().is_ok_and(|age| age < SETTLED)) {
        let line = format!("{done} after WebView2's browser process exited, with no crash report");
        return (recovery.say)(app, &line, false);
    }
    let Some(bytes) = bazar_core::read_small(&dir.join("watson_metadata"), WATSON_MAX) else {
        return;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Some(last) = text.rsplit("ApplicationName=").next() else {
        return;
    };
    let field = |name: &str| {
        let start = last.find(&format!("{name}="))? + name.len() + 1;
        last[start..].split(';').next()
    };
    let module = field("ModuleName").unwrap_or("?");
    let process = field("ProcessType").unwrap_or("?");
    let hint = if module.starts_with("RTSS") {
        ": RivaTuner's hook"
    } else {
        ""
    };
    let line = format!(
        "{done} after a crash; WebView2's last crash report: {module} in its {process} process{hint}. Reports in {}",
        dir.display()
    );
    (recovery.say)(app, &line, false);
}

fn crashpad(app: &AppHandle, recovery: &Recovery) -> PathBuf {
    (recovery.data_dir)(app).join(r"EBWebView\Crashpad")
}

fn kind_text(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> &'static str {
    match kind {
        COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => "browser process exited",
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => "page's process exited",
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE => "page stopped responding",
        COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => "GPU process exited (it restarts by itself)",
        _ => "helper process exited",
    }
}

unsafe fn details(args: &ICoreWebView2ProcessFailedEventArgs) -> String {
    let Ok(args) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() else {
        return "no details".into();
    };
    let mut code = 0;
    let code = unsafe { args.ExitCode(&mut code) }.map(|_| code);
    match code {
        Ok(code) => format!("exit code {:#x}", code as u32),
        Err(_) => "no exit code".into(),
    }
}
