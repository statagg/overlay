use crate::bridge::lock;
use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, FILE_TYPE_DISK, FILE_TYPE_PIPE, GetFileType,
    OPEN_EXISTING, ReadFile, WriteFile,
};
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_HANDLE,
    STD_OUTPUT_HANDLE, SetStdHandle, WriteConsoleW,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
#[cfg(target_arch = "x86_64")]
use windows_sys::{
    Wdk::System::Threading::{NtQueryInformationProcess, ProcessBasicInformation},
    Win32::System::Threading::{
        GetCurrentProcess, GetStartupInfoW, PROCESS_BASIC_INFORMATION, STARTUPINFOW,
    },
};

pub const LOG_DIR: &str = "logs";
pub const LOG_FILE: &str = r"logs\stata-overlay.log";
const OLD_LOGS: u32 = 5;
const PIPE_SIZE: u32 = 1 << 20;
const FLUSH_MARK: &str = "\u{1}bazar-log-flush\u{1}";
const FLUSH_WAIT: Duration = Duration::from_millis(250);
const MAX_LINE_BYTES: usize = 4 * 1024;
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;

struct Sink {
    file: Option<File>,
    tee: Tee,
    written: u64,
}

pub enum Tee {
    None,
    Raw(HANDLE),
    Console(HANDLE),
}

unsafe impl Send for Tee {}

static SINK: Mutex<Sink> = Mutex::new(Sink {
    file: None,
    tee: Tee::None,
    written: 0,
});
static READERS: AtomicU32 = AtomicU32::new(0);
static MARKS_SEEN: (Mutex<u64>, Condvar) = (Mutex::new(0), Condvar::new());

pub fn start(tee: Tee, to_file: bool) {
    let (file, appended) = if to_file { open_log(Path::new(LOG_DIR)) } else { (None, false) };
    let written = (file.as_ref()).and_then(|file| file.metadata().ok()).map_or(0, |meta| meta.len());
    *lock(&SINK) = Sink { file, tee, written };
    #[cfg(target_arch = "x86_64")]
    clear_shell_data();
    for (id, err) in [(STD_OUTPUT_HANDLE, false), (STD_ERROR_HANDLE, true)] {
        if let Some(read) = redirect(id) {
            let read = read as isize;
            let spawned = std::thread::Builder::new()
                .name(if err { "log-stderr" } else { "log-stdout" }.into())
                .spawn(move || read_lines(read as HANDLE));
            let reached = err || !unsafe { GetStdHandle(id) }.is_null();
            if spawned.is_ok() && reached {
                READERS.fetch_add(1, Relaxed);
            }
        }
    }
    if appended {
        eprintln!("[Tauri] The last run's log couldn't move to stata-overlay.1.log: this run's lines follow it");
    }
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        match SINK.try_lock() {
            Ok(mut sink) => {
                let name = std::thread::current().name().unwrap_or("<unnamed>").to_string();
                let mut text = format!("thread '{name}' {info}");
                let backtrace = std::backtrace::Backtrace::capture();
                if backtrace.status() == std::backtrace::BacktraceStatus::Captured {
                    text.push_str(&format!("\nstack backtrace:\n{backtrace}"));
                }
                for line in text.lines() {
                    record(&mut sink, line);
                }
            }
            Err(_) => default_hook(info),
        }
    }));
}

pub fn file_path() -> Option<std::path::PathBuf> {
    let writing = lock(&SINK).file.is_some();
    writing.then(|| std::path::absolute(LOG_FILE).ok()).flatten()
}

pub fn flush() {
    let readers = u64::from(READERS.load(Relaxed));
    if readers == 0 {
        return;
    }
    let (seen, met) = &MARKS_SEEN;
    let target = *lock(seen) + readers;
    let _ = writeln!(std::io::stdout(), "{FLUSH_MARK}");
    let _ = std::io::stdout().flush();
    let _ = writeln!(std::io::stderr(), "{FLUSH_MARK}");
    let deadline = Instant::now() + FLUSH_WAIT;
    let mut count = lock(seen);
    while *count < target {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        count = met.wait_timeout(count, left).map_or_else(|e| e.into_inner().0, |(count, _)| count);
    }
}

pub fn terminal() -> Tee {
    unsafe {
        let given = GetStdHandle(STD_OUTPUT_HANDLE);
        let redirected = !given.is_null()
            && given != INVALID_HANDLE_VALUE
            && matches!(GetFileType(given), FILE_TYPE_DISK | FILE_TYPE_PIPE);
        let attached = AttachConsole(ATTACH_PARENT_PROCESS) != 0;
        if redirected {
            return Tee::Raw(given);
        }
        if !attached {
            return Tee::None;
        }
        let name: Vec<u16> = "CONOUT$".encode_utf16().chain(Some(0)).collect();
        let console = CreateFileW(
            name.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null(),
            OPEN_EXISTING,
            0,
            std::ptr::null_mut(),
        );
        if console == INVALID_HANDLE_VALUE {
            Tee::None
        } else {
            Tee::Console(console)
        }
    }
}

fn open_log(dir: &Path) -> (Option<File>, bool) {
    let _ = std::fs::create_dir_all(dir);
    let old = |n: u32| dir.join(format!("stata-overlay.{n}.log"));
    let current = dir.join("stata-overlay.log");
    let _ = std::fs::remove_file(old(OLD_LOGS));
    for n in (1..OLD_LOGS).rev() {
        if old(n).exists() && !old(n + 1).exists() {
            let _ = std::fs::rename(old(n), old(n + 1));
        }
    }
    let moved = !current.exists() || (!old(1).exists() && std::fs::rename(&current, old(1)).is_ok());
    if moved {
        (File::create(&current).ok(), false)
    } else {
        let file = std::fs::OpenOptions::new().append(true).open(&current).ok();
        (file, true)
    }
}

fn turn_over(sink: &mut Sink, dir: &Path) {
    sink.file = None;
    let (file, appended) = open_log(dir);
    sink.file = file;
    sink.written = 0;
    let mb = MAX_LOG_BYTES >> 20;
    if appended {
        to_file(sink, &format!("[Tauri] The log is over {mb} MiB and couldn't move to stata-overlay.1.log: nothing more is written to it until the next start"));
        sink.file = None;
    } else {
        to_file(sink, &format!("[Tauri] The log passed {mb} MiB: the lines before are in stata-overlay.1.log"));
    }
}

fn cut_line(text: &str) -> std::borrow::Cow<'_, str> {
    if text.len() <= MAX_LINE_BYTES {
        return text.into();
    }
    let mut end = MAX_LINE_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… ({} more bytes)", &text[..end], text.len() - end).into()
}

#[cfg(target_arch = "x86_64")]
fn clear_shell_data() {
    const STARTF_HASSHELLDATA: u32 = 0x400;
    unsafe {
        let mut startup: STARTUPINFOW = std::mem::zeroed();
        GetStartupInfoW(&mut startup);
        if startup.dwFlags & STARTF_HASSHELLDATA == 0 {
            return;
        }
        let mut basic = PROCESS_BASIC_INFORMATION::default();
        let status = NtQueryInformationProcess(
            GetCurrentProcess(),
            ProcessBasicInformation,
            (&raw mut basic).cast(),
            size_of::<PROCESS_BASIC_INFORMATION>() as u32,
            std::ptr::null_mut(),
        );
        if status < 0 || basic.PebBaseAddress.is_null() {
            return;
        }
        let params = (*basic.PebBaseAddress).ProcessParameters;
        if params.is_null() {
            return;
        }
        let flags = params.cast::<u8>().add(0xA4).cast::<u32>();
        if *flags & STARTF_HASSHELLDATA != 0 {
            *flags &= !STARTF_HASSHELLDATA;
        }
    }
}

fn redirect(id: STD_HANDLE) -> Option<HANDLE> {
    let (mut read, mut write) = (std::ptr::null_mut(), std::ptr::null_mut());
    unsafe {
        if CreatePipe(&mut read, &mut write, std::ptr::null(), PIPE_SIZE) == 0 {
            return None;
        }
        if SetStdHandle(id, write) == 0 {
            return None;
        }
    }
    Some(read)
}

fn read_lines(pipe: HANDLE) {
    let mut buf = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    loop {
        let mut got = 0u32;
        let ok = unsafe {
            ReadFile(pipe, buf.as_mut_ptr(), buf.len() as u32, &mut got, std::ptr::null_mut())
        };
        if ok == 0 || got == 0 {
            break;
        }
        pending.extend_from_slice(&buf[..got as usize]);
        let Some(end) = pending.iter().rposition(|&b| b == b'\n') else {
            continue;
        };
        let complete: Vec<u8> = pending.drain(..=end).collect();
        let mut sink = lock(&SINK);
        for line in complete[..end].split(|&b| b == b'\n') {
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            if line == FLUSH_MARK.as_bytes() {
                *lock(&MARKS_SEEN.0) += 1;
                MARKS_SEEN.1.notify_all();
                continue;
            }
            record(&mut sink, &String::from_utf8_lossy(line));
        }
    }
    if !pending.is_empty() {
        record(&mut lock(&SINK), &String::from_utf8_lossy(&pending));
    }
}

fn record(sink: &mut Sink, text: &str) {
    let text = cut_line(text);
    file_line(sink, &text, Path::new(LOG_DIR), MAX_LOG_BYTES);
    match sink.tee {
        Tee::None => {}
        Tee::Raw(handle) => {
            let bytes = format!("{text}\r\n");
            let mut written = 0;
            unsafe {
                WriteFile(
                    handle,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                    &mut written,
                    std::ptr::null_mut(),
                )
            };
        }
        Tee::Console(handle) => {
            let wide: Vec<u16> = text.encode_utf16().chain("\r\n".encode_utf16()).collect();
            let mut written = 0;
            unsafe {
                WriteConsoleW(
                    handle,
                    wide.as_ptr().cast(),
                    wide.len() as u32,
                    &mut written,
                    std::ptr::null(),
                )
            };
        }
    }
}

fn file_line(sink: &mut Sink, text: &str, dir: &Path, cap: u64) {
    if sink.file.is_some() && sink.written >= cap {
        turn_over(sink, dir);
    }
    to_file(sink, text);
}

fn to_file(sink: &mut Sink, text: &str) {
    let Some(file) = &mut sink.file else {
        return;
    };
    let time = chrono::Local::now().format("%H:%M:%S%.3f").to_string();
    let line = format!("{time} {text}\r\n");
    if file.write_all(line.as_bytes()).is_ok() {
        sink.written += line.len() as u64;
    }
}
