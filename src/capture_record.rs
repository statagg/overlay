use crate::capture::{Output, PaperWhite, WhiteFrom};
use crate::ocr::ReadLine;
use serde::Serialize;
use serde_json::{Map, Value};
use std::sync::OnceLock;

pub const MAX_BYTES: usize = 4096;

const GAME_KEYS: [&str; 16] = [
    "PaperWhiteNits",
    "MaxLuminance",
    "HDRContrast",
    "Gamma",
    "GammaHD",
    "Contrast",
    "Window Mode",
    "Screen Resolution (Windowed)",
    "Game Resolution",
    "Resolution Scale",
    "Dynamic Resolution Scaling",
    "Safe Screen Percent",
    "Legacy Graphics Mode",
    "Color Blind Mode",
    "Color Blind Strength",
    "Low Vision Mode",
];

const GAME_TEXT: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub v: u32,
    pub hdr: Option<bool>,
    pub paper_white_nits: Option<f32>,
    pub paper_white_source: Option<&'static str>,
    pub windows_white_nits: Option<f32>,
    pub frame: Size,
    pub tooltip_box: Rect,
    pub layout_scale: Option<f32>,
    pub game: Option<Map<String, Value>>,
    pub windows_build: Option<String>,
    pub overlay_version: &'static str,
    pub models: Models,
    pub empty_lines_dropped: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Size {
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Models {
    pub ocr: Option<String>,
    pub tooltip: Option<String>,
}

impl Record {
    pub fn new(
        output: Option<&Output>,
        white: Option<PaperWhite>,
        frame: (u32, u32),
        tooltip: (u32, u32, u32, u32),
        lines: &[ReadLine],
    ) -> Record {
        let game = crate::capture::settings_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|json| game_settings(&json));
        Record::with_game(output, white, frame, tooltip, lines, game)
    }

    fn with_game(
        output: Option<&Output>,
        white: Option<PaperWhite>,
        (width, height): (u32, u32),
        (x, y, w, h): (u32, u32, u32, u32),
        lines: &[ReadLine],
        game: Option<Map<String, Value>>,
    ) -> Record {
        Record {
            v: 1,
            hdr: output.map(|o| o.hdr),
            paper_white_nits: white.map(|white| tenths(white.value * 160.0)),
            paper_white_source: white.map(|white| source(white.from)),
            windows_white_nits: (output.filter(|o| o.hdr))
                .and_then(Output::sdr_white_nits)
                .map(tenths),
            frame: Size { w: width, h: height },
            tooltip_box: Rect { x, y, w, h },
            layout_scale: None,
            game,
            windows_build: windows_build().clone(),
            overlay_version: env!("CARGO_PKG_VERSION"),
            models: models().clone(),
            empty_lines_dropped: Some(lines.iter().filter(|l| l.text.trim().is_empty()).count() as u32),
        }
    }

    pub fn json(&self) -> Option<Value> {
        let json = serde_json::to_value(self).ok()?;
        let size = json.to_string().len();
        if size > MAX_BYTES {
            println!("[Capture] The capture record is {size} bytes, over {MAX_BYTES}: not sent");
            return None;
        }
        Some(json)
    }
}

fn source(from: WhiteFrom) -> &'static str {
    match from {
        WhiteFrom::File => "game_settings",
        WhiteFrom::Measured | WhiteFrom::Last => "measured",
        WhiteFrom::Default => "default",
    }
}

fn tenths(value: f32) -> f32 {
    (value * 10.0).round() / 10.0
}

fn game_settings(json: &str) -> Option<Map<String, Value>> {
    let Value::Object(settings) = serde_json::from_str(json.trim_start_matches('\u{feff}')).ok()? else {
        return None;
    };
    Some(
        (GAME_KEYS.iter())
            .filter_map(|&key| {
                let value = settings.get(key)?;
                let sent = match value {
                    Value::Number(_) | Value::Bool(_) => true,
                    Value::String(text) => text.len() <= GAME_TEXT,
                    _ => false,
                };
                sent.then(|| (key.to_string(), value.clone()))
            })
            .collect(),
    )
}

fn models() -> &'static Models {
    static MODELS: OnceLock<Models> = OnceLock::new();
    MODELS.get_or_init(|| Models {
        ocr: file_hash("ocr.onnx"),
        tooltip: file_hash("tooltip.onnx"),
    })
}

fn file_hash(path: &str) -> Option<String> {
    use windows_sys::Win32::Security::Cryptography::{BCRYPT_SHA256_ALG_HANDLE, BCryptHash};
    let bytes = std::fs::read(path).ok()?;
    let mut digest = [0u8; 32];
    let status = unsafe {
        BCryptHash(
            BCRYPT_SHA256_ALG_HANDLE,
            std::ptr::null(),
            0,
            bytes.as_ptr(),
            u32::try_from(bytes.len()).ok()?,
            digest.as_mut_ptr(),
            digest.len() as u32,
        )
    };
    (status == 0).then(|| digest[..8].iter().map(|b| format!("{b:02x}")).collect())
}

fn windows_build() -> &'static Option<String> {
    static BUILD: OnceLock<Option<String>> = OnceLock::new();
    BUILD.get_or_init(|| {
        use windows_sys::Win32::System::Registry::{
            HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW,
        };
        let wide = |s: &str| -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() };
        let key = wide(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion");
        let (build_name, update_name) = (wide("CurrentBuild"), wide("UBR"));
        let mut build = [0u16; 32];
        let mut build_size = (build.len() * 2) as u32;
        let mut update = 0u32;
        let mut update_size = 4u32;
        let (found_build, found_update) = unsafe {
            (
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    build_name.as_ptr(),
                    RRF_RT_REG_SZ,
                    std::ptr::null_mut(),
                    build.as_mut_ptr().cast(),
                    &mut build_size,
                ),
                RegGetValueW(
                    HKEY_LOCAL_MACHINE,
                    key.as_ptr(),
                    update_name.as_ptr(),
                    RRF_RT_REG_DWORD,
                    std::ptr::null_mut(),
                    (&mut update as *mut u32).cast(),
                    &mut update_size,
                ),
            )
        };
        if found_build != 0 {
            return None;
        }
        let len = (build_size as usize / 2).saturating_sub(1).min(build.len());
        let build = String::from_utf16_lossy(&build[..len]);
        Some(if found_update == 0 { format!("{build}.{update}") } else { build })
    })
}
