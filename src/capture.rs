use image::RgbaImage;
use pixel_match::{ReaderTable, ToneTable};
use std::error::Error;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::Win32::Devices::Display::{
    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL, DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
    DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_DEVICE_INFO_TYPE, DISPLAYCONFIG_MODE_INFO,
    DISPLAYCONFIG_PATH_INFO, DISPLAYCONFIG_SDR_WHITE_LEVEL, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
    DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
};
use windows::Win32::Foundation::{E_FAIL, ERROR_SUCCESS, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, IDXGIAdapter, IDXGIAdapter1, IDXGIFactory1,
    IDXGIOutput6, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

const WAIT: Duration = Duration::from_millis(200);
const ACQUIRE_MS: u32 = 50;

#[derive(Debug, Clone)]
pub struct Output {
    pub name: String,
    pub hdr: bool,
    pub sdr_white_level: Option<u32>,
}

impl Output {
    pub fn sdr_white_nits(&self) -> Option<f32> {
        self.sdr_white_level.map(|raw| raw as f32 / 1000.0 * 80.0)
    }

    pub fn white(&self) -> f32 {
        match self.sdr_white_nits() {
            Some(nits) if self.hdr && nits > 0.0 => nits / 80.0,
            _ => 1.0,
        }
    }
}

pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
    pub rebuilt: bool,
    pub timings: Timings,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Timings {
    pub setup: f64,
}

impl Frame {
    pub fn to_sdr(&self, table: &ToneTable) -> RgbaImage {
        let (width, height) = (self.width as usize, self.height as usize);
        let mut out = vec![0u8; width * height * 4];
        table.map(&self.pixels, width, height, width * 8, &mut out);
        RgbaImage::from_raw(self.width, self.height, out).expect("4 bytes a pixel")
    }
}

const DEFAULT_WHITE: f32 = 1.25;
const DETECTOR_WHITES: f32 = 3.0;
const MEASURABLE: std::ops::RangeInclusive<f32> = 0.25..=4.0;
const LOW_WHITE: f32 = 0.5;
const AGREE: f32 = 0.02;
const OFF_FILE: f32 = 0.10;
const FILE_NITS: std::ops::RangeInclusive<f32> = 40.0..=1000.0;

pub struct Shot {
    pub screen: RgbaImage,
    pub hdr: Option<Hdr>,
    pub output: Option<Output>,
}

pub struct Hdr {
    pub frame: Frame,
    pub white: PaperWhite,
    pub windows_white: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaperWhite {
    pub value: f32,
    pub from: WhiteFrom,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WhiteFrom {
    File,
    Measured,
    Last,
    Default,
}

impl std::fmt::Display for PaperWhite {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let from = match self.from {
            WhiteFrom::File => "the game's settings",
            WhiteFrom::Measured => "measured",
            WhiteFrom::Last => "the last measured",
            WhiteFrom::Default => "the game's default",
        };
        write!(f, "paper white {:.3} ({from})", self.value)
    }
}

#[derive(Debug, Default)]
struct Whites {
    file: Option<f32>,
    last: Option<f32>,
    previous: Option<f32>,
}

impl Whites {
    fn current(&self) -> PaperWhite {
        let (value, from) = match (self.file, self.last) {
            (Some(value), _) => (value, WhiteFrom::File),
            (None, Some(value)) => (value, WhiteFrom::Last),
            (None, None) => (DEFAULT_WHITE, WhiteFrom::Default),
        };
        PaperWhite { value, from }
    }

    fn measured(&mut self, measured: Option<f32>) -> (PaperWhite, Option<&'static str>) {
        let measured = measured.filter(|m| MEASURABLE.contains(m));
        let previous = std::mem::replace(&mut self.previous, measured);
        if let Some(file) = self.file {
            let why = measured
                .filter(|m| (m - file).abs() > OFF_FILE * file)
                .map(|_| "off the game's settings");
            return (self.current(), why);
        }
        let pair = measured
            .zip(previous)
            .filter(|(m, p)| (m - p).abs() <= AGREE * p)
            .map(|(m, _)| m);
        let Some(m) = measured else {
            return (self.current(), None);
        };
        let plausible = m >= LOW_WHITE && self.last.is_none_or(|last| m >= last / 2.0);
        if plausible || pair.is_some() {
            self.last = Some(m);
            return (PaperWhite { value: m, from: WhiteFrom::Measured }, None);
        }
        (self.current(), Some("under 0.5 or half the last, once"))
    }
}

static WHITES: Mutex<Whites> = Mutex::new(Whites {
    file: None,
    last: None,
    previous: None,
});

fn settings_white(json: &str) -> Option<f32> {
    let settings: serde_json::Value = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()?;
    let nits = settings.get("PaperWhiteNits")?.as_f64()? as f32;
    FILE_NITS.contains(&nits).then_some(nits / 160.0)
}

pub(crate) fn settings_path() -> Option<std::path::PathBuf> {
    use windows_sys::Win32::System::Com::CoTaskMemFree;
    use windows_sys::Win32::UI::Shell::{FOLDERID_SavedGames, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    let mut path: windows_sys::core::PWSTR = std::ptr::null_mut();
    let folder = unsafe {
        let ok = SHGetKnownFolderPath(&FOLDERID_SavedGames, KF_FLAG_DEFAULT as u32, std::ptr::null_mut(), &mut path) == 0;
        let folder = (ok && !path.is_null()).then(|| {
            let len = (0..).take_while(|&i| *path.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(path, len))
        });
        CoTaskMemFree(path as *const _);
        folder
    };
    Some(std::path::Path::new(&folder?).join("Diablo II Resurrected").join("Settings.json"))
}

#[derive(Debug, Default)]
struct SettingsFile {
    modified: Option<std::time::SystemTime>,
    said_none: bool,
}

impl SettingsFile {
    fn looked(
        &mut self,
        path: &std::path::Path,
        modified: std::io::Result<std::time::SystemTime>,
        read: impl FnOnce() -> Option<f32>,
        whites: &mut Whites,
    ) -> Option<String> {
        let white = match modified {
            Ok(now) if self.modified == Some(now) => return None,
            Ok(now) => read().map(|white| (now, white)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.modified = None;
                whites.file = None;
                return self.none(path);
            }
            Err(_) => None,
        };
        match white {
            Some((now, white)) => {
                self.modified = Some(now);
                self.said_none = false;
                let new = whites.file != Some(white);
                whites.file = Some(white);
                new.then(|| format!("The game's settings: paper white {white:.3}"))
            }
            None if whites.file.is_some() => None,
            None => self.none(path),
        }
    }

    fn none(&mut self, path: &std::path::Path) -> Option<String> {
        let said = std::mem::replace(&mut self.said_none, true);
        (!said).then(|| format!("No paper white in the game's settings ({}): measured on tooltips", path.display()))
    }
}

fn refresh_settings() {
    static SEEN: Mutex<Option<(std::path::PathBuf, SettingsFile)>> = Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if seen.is_none() {
        let Some(path) = settings_path() else {
            return;
        };
        *seen = Some((path, SettingsFile::default()));
    }
    let (path, file) = seen.as_mut().expect("set above");
    let modified = std::fs::metadata(&*path).and_then(|m| m.modified());
    let read = || std::fs::read_to_string(&*path).ok().as_deref().and_then(settings_white);
    let mut whites = WHITES.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(line) = file.looked(path, modified, read, &mut whites) {
        println!("[Capture] {line}");
    }
}

impl Hdr {
    pub fn new(frame: Frame, windows_white: f32) -> Hdr {
        let white = WHITES.lock().unwrap_or_else(|e| e.into_inner()).current();
        Hdr {
            frame,
            white,
            windows_white,
        }
    }

    pub fn sdr_window(&self, screen: &mut RgbaImage, (x, y, w, h): (i32, i32, i32, i32)) {
        let (width, height) = (self.frame.width as i32, self.frame.height as i32);
        let (left, top) = (x.clamp(0, width), y.clamp(0, height));
        let (right, bottom) = ((x + w).clamp(left, width), (y + h).clamp(top, height));
        let (w, h) = ((right - left) as usize, (bottom - top) as usize);
        if w == 0 || h == 0 {
            return;
        }
        let (left, top, width) = (left as usize, top as usize, width as usize);
        let mut out = vec![0u8; w * h * 4];
        table(self.windows_white).map(
            &self.frame.pixels[(top * width + left) * 8..],
            w,
            h,
            width * 8,
            &mut out,
        );
        let screen_row = width * 4;
        let pixels: &mut [u8] = screen;
        for (row, mapped) in out.chunks_exact(w * 4).enumerate() {
            let at = (top + row) * screen_row + left * 4;
            pixels[at..at + w * 4].copy_from_slice(mapped);
        }
    }

    pub fn screen(&self) -> RgbaImage {
        self.frame.to_sdr(&table(self.white.value))
    }

    pub fn detector_screen(&self) -> RgbaImage {
        self.frame.to_sdr(&table(DETECTOR_WHITES * self.white.value))
    }

    pub fn reader_screen(&self) -> RgbaImage {
        self.reader_crop((0, 0, self.frame.width, self.frame.height))
    }

    pub fn reader_crop(&self, (x, y, w, h): (u32, u32, u32, u32)) -> RgbaImage {
        let (x, y, width) = (x as usize, y as usize, self.frame.width as usize);
        let mut out = vec![0u8; w as usize * h as usize * 4];
        reader_table(self.white.value).map(
            &self.frame.pixels[(y * width + x) * 8..],
            w as usize,
            h as usize,
            width * 8,
            &mut out,
        );
        RgbaImage::from_raw(w, h, out).expect("4 bytes a pixel")
    }

    pub fn measure_white(&mut self, bbox: (u32, u32, u32, u32)) -> Option<RgbaImage> {
        let mut whites = WHITES.lock().unwrap_or_else(|e| e.into_inner());
        self.measure_white_with(bbox, &mut whites)
    }

    fn measure_white_with(
        &mut self,
        (x, y, w, h): (u32, u32, u32, u32),
        whites: &mut Whites,
    ) -> Option<RgbaImage> {
        let (width, height) = (self.frame.width, self.frame.height);
        let (x, y) = (x.min(width), y.min(height));
        let (w, h) = (w.min(width - x), h.min(height - y));
        let margin = w / 5;
        let measured = pixel_match::paper_white(
            &self.frame.pixels,
            width as usize * 8,
            (
                (x + margin) as usize,
                y as usize,
                (w - 2 * margin) as usize,
                h as usize,
            ),
        );
        let (white, why) = whites.measured(measured);
        match (measured, why) {
            (Some(measured), Some(why)) => {
                println!("[Capture] {measured:.3} measured on this tooltip, not taken ({why}): {white}")
            }
            (None, _) => println!("[Capture] No paper white on this tooltip: {white}"),
            _ => {}
        }
        let moved = white.value != self.white.value;
        self.white = white;
        moved.then(|| self.screen())
    }
}

static TABLES: Mutex<Vec<(f32, std::sync::Arc<ToneTable>)>> = Mutex::new(Vec::new());

static READER_TABLES: Mutex<Vec<(f32, std::sync::Arc<ReaderTable>)>> = Mutex::new(Vec::new());

fn table(white: f32) -> std::sync::Arc<ToneTable> {
    cached(&TABLES, white, ToneTable::new)
}

fn reader_table(white: f32) -> std::sync::Arc<ReaderTable> {
    cached(&READER_TABLES, white, ReaderTable::new)
}

fn cached<T>(
    tables: &Mutex<Vec<(f32, std::sync::Arc<T>)>>,
    white: f32,
    make: impl FnOnce(f32) -> T,
) -> std::sync::Arc<T> {
    const KEPT: usize = 6;
    let mut tables = tables.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, table)) = tables.iter().find(|(w, _)| *w == white) {
        return table.clone();
    }
    let table = std::sync::Arc::new(make(white));
    if tables.len() == KEPT {
        tables.remove(0);
    }
    tables.push((white, table.clone()));
    table
}

pub fn shoot() -> Result<Shot, Box<dyn Error>> {
    let output = primary_output();
    log_path(&output);
    if let Ok(output) = &output
        && output.hdr
    {
        match grab() {
            Ok(frame) => {
                refresh_settings();
                let hdr = Hdr::new(frame, output.white());
                return Ok(Shot {
                    screen: hdr.screen(),
                    hdr: Some(hdr),
                    output: Some(output.clone()),
                });
            }
            Err(e) => println!("[Capture] {e}: GDI's capture this time"),
        }
    }
    Ok(Shot {
        screen: gdi()?,
        hdr: None,
        output: output.ok(),
    })
}

pub fn gdi() -> Result<RgbaImage, Box<dyn Error>> {
    let screens = screenshots::Screen::all()?;
    let screen = screens
        .iter()
        .find(|s| s.display_info.is_primary)
        .or(screens.first())
        .ok_or("No screen found")?;
    Ok(screen.capture()?)
}

pub fn prepare() {
    let output = primary_output();
    log_path(&output);
    if !output.is_ok_and(|o| o.hdr) {
        return;
    }
    let mut slot = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let made = current(&mut slot).and_then(|state| {
        if state.device.is_some() {
            return Ok(());
        }
        let device = Device::new(&state.adapter)?;
        let duplication = duplicate(&state.output, &device.device)?;
        state.device = Some(Device {
            duplication: Some(duplication),
            ..device
        });
        Ok(())
    });
    if let Err(e) = made {
        println!("[Capture] The float capture could not be set up: {e}");
    }
}

fn log_path(output: &Result<Output, Box<dyn Error>>) {
    static SAID: Mutex<String> = Mutex::new(String::new());
    let line = match output {
        Ok(o) if o.hdr => format!(
            "[Capture] HDR on ({}, SDR white {:.0} nits): the float capture, the screen at the game's paper white, the tooltip SDR-like",
            o.name,
            o.sdr_white_nits().unwrap_or(0.0)
        ),
        Ok(o) => format!("[Capture] HDR off ({}): GDI's capture", o.name),
        Err(e) => format!("[Capture] The display could not be read ({e}): GDI's capture"),
    };
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if *said != line {
        println!("{line}");
        *said = line;
    }
}

struct State {
    factory: IDXGIFactory1,
    adapter: IDXGIAdapter1,
    output: IDXGIOutput6,
    name: String,
    device: Option<Device>,
}

struct Device {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    duplication: Option<IDXGIOutputDuplication>,
    staging: Option<(ID3D11Texture2D, D3D11_TEXTURE2D_DESC)>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

pub fn primary_output() -> Result<Output, Box<dyn Error>> {
    let mut slot = STATE.lock().unwrap_or_else(|e| e.into_inner());
    read_output(current(&mut slot)?)
}

pub fn grab() -> Result<Frame, Box<dyn Error>> {
    let started = Instant::now();
    let mut slot = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = current(&mut slot)?;
    if state.device.is_none() {
        state.device = Some(Device::new(&state.adapter)?);
    }
    let device = state.device.as_mut().expect("made above");
    let mut rebuilt = false;
    loop {
        if device.duplication.is_none() {
            device.duplication = Some(duplicate(&state.output, &device.device)?);
        }
        let setup = started.elapsed().as_secs_f64() * 1000.0;
        match device.next_frame() {
            Ok(mut frame) => {
                frame.rebuilt = rebuilt;
                frame.timings.setup = setup;
                return Ok(frame);
            }
            Err(e) => match after_failure(e.code(), rebuilt) {
                AfterFailure::Rebuild => {
                    device.duplication = None;
                    rebuilt = true;
                }
                AfterFailure::StillScreen => {
                    return Err(format!(
                        "Desktop Duplication: no frame presented in {} ms (a still screen)",
                        WAIT.as_millis()
                    )
                    .into());
                }
                AfterFailure::DropDevice => {
                    state.device = None;
                    return Err(format!("Desktop Duplication: {e}").into());
                }
                AfterFailure::DropDuplication => {
                    device.duplication = None;
                    return Err(format!("Desktop Duplication: {e}").into());
                }
            },
        }
    }
}

#[derive(Debug, PartialEq)]
enum AfterFailure {
    Rebuild,
    StillScreen,
    DropDevice,
    DropDuplication,
}

fn after_failure(code: windows::core::HRESULT, rebuilt: bool) -> AfterFailure {
    if code == DXGI_ERROR_ACCESS_LOST && !rebuilt {
        AfterFailure::Rebuild
    } else if code == DXGI_ERROR_WAIT_TIMEOUT {
        AfterFailure::StillScreen
    } else if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET {
        AfterFailure::DropDevice
    } else {
        AfterFailure::DropDuplication
    }
}

fn current(slot: &mut Option<State>) -> Result<&mut State, Box<dyn Error>> {
    if slot.as_ref().is_some_and(|s| unsafe { !s.factory.IsCurrent().as_bool() }) {
        *slot = None;
    }
    if slot.is_none() {
        *slot = Some(find_primary()?);
    }
    Ok(slot.as_mut().expect("made above"))
}

fn find_primary() -> Result<State, Box<dyn Error>> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut a = 0;
        while let Ok(adapter) = factory.EnumAdapters1(a) {
            let mut o = 0;
            while let Ok(output) = adapter.EnumOutputs(o) {
                let desc = output.GetDesc()?;
                let at = desc.DesktopCoordinates;
                if desc.AttachedToDesktop.as_bool() && at.left == 0 && at.top == 0 {
                    return Ok(State {
                        name: wide(&desc.DeviceName),
                        output: output.cast()?,
                        factory,
                        adapter,
                        device: None,
                    });
                }
                o += 1;
            }
            a += 1;
        }
    }
    Err("DXGI lists no output at 0, 0 (the primary monitor)".into())
}

fn read_output(state: &State) -> Result<Output, Box<dyn Error>> {
    let desc = unsafe { state.output.GetDesc1()? };
    let config = display_config(&state.name);
    Ok(Output {
        name: state.name.clone(),
        hdr: desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        sdr_white_level: config.sdr_white_level,
    })
}

#[derive(Default)]
struct DisplayConfig {
    sdr_white_level: Option<u32>,
}

fn display_config(name: &str) -> DisplayConfig {
    unsafe {
        let (mut path_count, mut mode_count) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count)
            != ERROR_SUCCESS
        {
            return DisplayConfig::default();
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); path_count as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); mode_count as usize];
        if QueryDisplayConfig(
            QDC_ONLY_ACTIVE_PATHS,
            &mut path_count,
            paths.as_mut_ptr(),
            &mut mode_count,
            modes.as_mut_ptr(),
            None,
        ) != ERROR_SUCCESS
        {
            return DisplayConfig::default();
        }
        for path in &paths[..path_count as usize] {
            let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: info_header::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    path.sourceInfo.adapterId,
                    path.sourceInfo.id,
                ),
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut source.header) != 0
                || wide(&source.viewGdiDeviceName) != name
            {
                continue;
            }
            let (adapter, id) = (path.targetInfo.adapterId, path.targetInfo.id);
            let mut white = DISPLAYCONFIG_SDR_WHITE_LEVEL {
                header: info_header::<DISPLAYCONFIG_SDR_WHITE_LEVEL>(
                    DISPLAYCONFIG_DEVICE_INFO_GET_SDR_WHITE_LEVEL,
                    adapter,
                    id,
                ),
                ..Default::default()
            };
            let white = (DisplayConfigGetDeviceInfo(&mut white.header) == 0)
                .then_some(white.SDRWhiteLevel);
            return DisplayConfig {
                sdr_white_level: white,
            };
        }
        DisplayConfig::default()
    }
}

fn info_header<T>(
    kind: DISPLAYCONFIG_DEVICE_INFO_TYPE,
    adapter: LUID,
    id: u32,
) -> DISPLAYCONFIG_DEVICE_INFO_HEADER {
    DISPLAYCONFIG_DEVICE_INFO_HEADER {
        r#type: kind,
        size: std::mem::size_of::<T>() as u32,
        adapterId: adapter,
        id,
    }
}

fn duplicate(
    output: &IDXGIOutput6,
    device: &ID3D11Device,
) -> windows::core::Result<IDXGIOutputDuplication> {
    unsafe {
        let duplication = output.DuplicateOutput1(device, 0, &[DXGI_FORMAT_R16G16B16A16_FLOAT])?;
        let rotation = duplication.GetDesc().Rotation;
        if rotation != DXGI_MODE_ROTATION_IDENTITY && rotation != DXGI_MODE_ROTATION_UNSPECIFIED {
            return Err(windows::core::Error::new(E_FAIL, "the monitor is rotated"));
        }
        Ok(duplication)
    }
}

impl Device {
    fn new(adapter: &IDXGIAdapter1) -> Result<Device, Box<dyn Error>> {
        let (mut device, mut context) = (None, None);
        unsafe {
            D3D11CreateDevice(
                &adapter.cast::<IDXGIAdapter>()?,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        Ok(Device {
            device: device.ok_or("D3D11CreateDevice gave no device")?,
            context: context.ok_or("D3D11CreateDevice gave no context")?,
            duplication: None,
            staging: None,
        })
    }

    fn next_frame(&mut self) -> windows::core::Result<Frame> {
        let duplication = self.duplication.clone().expect("made by grab");
        let started = Instant::now();
        loop {
            let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource: Option<IDXGIResource> = None;
            match unsafe { duplication.AcquireNextFrame(ACQUIRE_MS, &mut info, &mut resource) } {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT && started.elapsed() < WAIT => {
                    continue;
                }
                Err(e) => return Err(e),
            }
            if info.LastPresentTime == 0 {
                unsafe { duplication.ReleaseFrame()? };
                if started.elapsed() >= WAIT {
                    return Err(DXGI_ERROR_WAIT_TIMEOUT.into());
                }
                continue;
            }
            let pixels = resource
                .ok_or_else(|| windows::core::Error::new(E_FAIL, "a frame without a picture"))
                .and_then(|resource| self.copy(&resource));
            let released = unsafe { duplication.ReleaseFrame() };
            let (pixels, width, height) = pixels?;
            released?;
            return Ok(Frame {
                width,
                height,
                pixels,
                rebuilt: false,
                timings: Timings {
                    setup: 0.0,
                },
            });
        }
    }

    fn copy(&mut self, resource: &IDXGIResource) -> windows::core::Result<(Vec<u8>, u32, u32)> {
        let texture: ID3D11Texture2D = resource.cast()?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe { texture.GetDesc(&mut desc) };
        if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT {
            return Err(windows::core::Error::new(
                E_FAIL,
                format!("the frame came in DXGI format {}, not float", desc.Format.0),
            ));
        }
        let fits = self.staging.as_ref().is_some_and(|(_, kept)| {
            (kept.Width, kept.Height, kept.Format) == (desc.Width, desc.Height, desc.Format)
        });
        if !fits {
            let mut staging_desc = desc;
            staging_desc.Usage = D3D11_USAGE_STAGING;
            staging_desc.BindFlags = 0;
            staging_desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            staging_desc.MiscFlags = 0;
            let mut staging = None;
            unsafe {
                self.device
                    .CreateTexture2D(&staging_desc, None, Some(&mut staging))?
            };
            let staging = staging
                .ok_or_else(|| windows::core::Error::new(E_FAIL, "no staging texture"))?;
            self.staging = Some((staging, desc));
        }
        let staging = &self.staging.as_ref().expect("made above").0;
        let (width, height) = (desc.Width as usize, desc.Height as usize);
        let mut pixels = Vec::with_capacity(width * height * 8);
        unsafe {
            self.context.CopyResource(staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let pitch = mapped.RowPitch as usize;
            let base = mapped.pData as *const u8;
            for y in 0..height {
                pixels.extend_from_slice(std::slice::from_raw_parts(base.add(y * pitch), width * 8));
            }
            self.context.Unmap(staging, 0);
        }
        Ok((pixels, desc.Width, desc.Height))
    }
}

fn wide(s: &[u16]) -> String {
    String::from_utf16_lossy(&s[..s.iter().position(|&c| c == 0).unwrap_or(s.len())])
}
