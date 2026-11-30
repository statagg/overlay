use crate::pipeline::{Bbox, TextColor, line_boxes};
use image::imageops::FilterType;
use image::{DynamicImage, RgbaImage};
use ort::session::Session;
use ort::value::TensorRef;
use std::error::Error;

const HEIGHT: u32 = 32;
const WIDTH_STEP: u32 = 32;
const BLANK: usize = 0;

pub struct LineReader {
    session: Session,
    charset: Vec<char>,
}

#[derive(Debug, Clone)]
pub struct ReadLine {
    pub text: String,
    pub bbox: Bbox,
    pub color: Option<TextColor>,
}

impl LineReader {
    pub fn load(path: &str) -> Result<Self, Box<dyn Error>> {
        let session = Session::builder()?.commit_from_file(path)?;
        let charset = session
            .metadata()?
            .custom("charset")
            .ok_or("the OCR model has no charset in its metadata")?
            .chars()
            .collect();
        Ok(Self { session, charset })
    }

    pub fn warm_up(&mut self) -> Result<(), Box<dyn Error>> {
        self.read_line(RgbaImage::new(320, 35)).map(|_| ())
    }

    pub fn read_lines(&mut self, tooltip: &RgbaImage) -> Result<Vec<ReadLine>, Box<dyn Error>> {
        let mut lines = Vec::new();
        for (bbox, color) in line_boxes(tooltip) {
            let (x, y, w, h) = bbox;
            let crop = image::imageops::crop_imm(tooltip, x, y, w, h).to_image();
            lines.push(ReadLine {
                text: self.read_line(crop)?,
                bbox,
                color,
            });
        }
        Ok(lines)
    }

    pub(crate) fn read_line(&mut self, crop: RgbaImage) -> Result<String, Box<dyn Error>> {
        let (input, width) = preprocess(crop);
        let tensor =
            TensorRef::from_array_view((vec![1i64, 3, HEIGHT as i64, width as i64], &*input))?;
        let outputs = self.session.run(ort::inputs![tensor])?;
        let (shape, logits) = outputs["logits"].try_extract_tensor::<f32>()?;
        Ok(decode(logits, shape[2] as usize, &self.charset))
    }
}

fn preprocess(crop: RgbaImage) -> (Vec<f32>, usize) {
    let scaled = (crop.width() as f32 * HEIGHT as f32 / crop.height() as f32).round() as u32;
    let resized = DynamicImage::ImageRgba8(crop)
        .resize_exact(scaled.max(1), HEIGHT, FilterType::Triangle)
        .into_rgba8();
    let width = resized.width().div_ceil(WIDTH_STEP) * WIDTH_STEP;
    let plane = (HEIGHT * width) as usize;
    let mut data = vec![0f32; 3 * plane];
    for (x, y, pixel) in resized.enumerate_pixels() {
        let at = (y * width + x) as usize;
        for c in 0..3 {
            data[c * plane + at] = pixel[c] as f32 / 255.0;
        }
    }
    (data, width as usize)
}

fn decode(logits: &[f32], classes: usize, charset: &[char]) -> String {
    let mut text = String::new();
    let mut previous = BLANK;
    for step in logits.chunks_exact(classes) {
        let best = step
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or(BLANK, |(i, _)| i);
        if best != previous && best != BLANK {
            text.extend(charset.get(best - 1));
        }
        previous = best;
    }
    text
}
