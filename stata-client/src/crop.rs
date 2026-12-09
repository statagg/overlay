use std::fmt;

pub const MAX_CROP_BYTES: usize = 300 * 1024;

pub const MAX_CROP_SIDE: u32 = 2560;

const QUALITY: f32 = 80.0;

const FALLBACK_QUALITIES: [f32; 3] = [65.0, 50.0, 35.0];

#[derive(Debug, Clone, PartialEq)]
pub enum CropError {
    BadImage(String),
    TooLarge {
        width: u32,
        height: u32,
    },
    TooHeavy(usize),
    Encoder(String),
}

impl fmt::Display for CropError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CropError::BadImage(why) => write!(f, "the crop is not an image: {why}"),
            CropError::TooLarge { width, height } => write!(
                f,
                "the crop is {width}x{height}, the site takes at most {MAX_CROP_SIDE} px a side"
            ),
            CropError::TooHeavy(bytes) => write!(
                f,
                "the crop is {} KB as WebP, the site takes at most {} KB",
                bytes / 1024,
                MAX_CROP_BYTES / 1024
            ),
            CropError::Encoder(why) => write!(f, "WebP encoding failed: {why}"),
        }
    }
}

impl std::error::Error for CropError {}

pub fn encode_crop(rgba: &[u8], width: u32, height: u32) -> Result<Vec<u8>, CropError> {
    if width == 0 || height == 0 {
        return Err(CropError::BadImage(format!("{width}x{height}")));
    }
    if rgba.len() != width as usize * height as usize * 4 {
        return Err(CropError::BadImage(format!(
            "{} bytes for {width}x{height} RGBA",
            rgba.len()
        )));
    }
    if width > MAX_CROP_SIDE || height > MAX_CROP_SIDE {
        return Err(CropError::TooLarge { width, height });
    }
    let rgb: Vec<u8> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .flat_map(|&[r, g, b, _]| [r, g, b])
        .collect();
    let encoder = webp::Encoder::from_rgb(&rgb, width, height);
    let mut config = webp::WebPConfig::new()
        .map_err(|()| CropError::Encoder("libwebp refused its default config".into()))?;
    config.lossless = 0;
    config.use_sharp_yuv = 1;
    let mut smallest = usize::MAX;
    for quality in std::iter::once(QUALITY).chain(FALLBACK_QUALITIES) {
        config.quality = quality;
        let encoded = encoder
            .encode_advanced(&config)
            .map_err(|e| CropError::Encoder(format!("{e:?}")))?;
        if encoded.len() <= MAX_CROP_BYTES {
            return Ok(encoded.to_vec());
        }
        smallest = smallest.min(encoded.len());
    }
    Err(CropError::TooHeavy(smallest))
}
