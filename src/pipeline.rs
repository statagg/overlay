use crate::affixes;
use crate::catalog::{self, KnownItem, OnItem, StatRoll};
use crate::lexicon;
use crate::ocr::{LineReader, ReadLine};
use crate::site;
use crate::stat_text;
use image::{DynamicImage, GenericImageView, RgbaImage, codecs::jpeg::JpegEncoder};
use ort::session::Session;
use ort::value::TensorRef;
use regex::Regex;
use screenshots::Screen;
use std::error::Error;
use std::sync::OnceLock;

const ONNX_INPUT_SIZE: u32 = 512;
const CONFIDENCE_THRESHOLD: f32 = 0.25;

pub type Bbox = (u32, u32, u32, u32);

#[derive(Debug, Clone, Default)]
pub struct D2Item {
    pub name: String,
    pub rarity: String,
    pub base_item: Option<String>,
    pub required_level: Option<u32>,
    pub stats: Vec<String>,
    pub damage: Option<String>,
    pub speed: Option<String>,
    pub defense: Option<u32>,
    pub rolls: Vec<Option<StatRoll>>,
    pub defense_roll: Option<StatRoll>,
    pub defense_base: Option<u32>,
    pub base_defense: Option<StatRoll>,
    pub superior_ed: Option<u32>,
    pub max_sockets: Option<u32>,
    pub base_tier: Option<String>,
    pub catalog_id: Option<String>,
    pub filler: Option<crate::filler::Filler>,
}

fn preprocess_for_yolo(img: &DynamicImage) -> (Vec<f32>, f32, f32, f32) {
    let (orig_w, orig_h) = (img.width(), img.height());
    let scale =
        (ONNX_INPUT_SIZE as f32 / orig_w as f32).min(ONNX_INPUT_SIZE as f32 / orig_h as f32);
    let new_w = (orig_w as f32 * scale).round() as u32;
    let new_h = (orig_h as f32 * scale).round() as u32;

    let px = (ONNX_INPUT_SIZE - new_w) / 2;
    let py = (ONNX_INPUT_SIZE - new_h) / 2;

    let resized = img
        .resize_exact(new_w, new_h, image::imageops::FilterType::Triangle)
        .into_rgba8();

    let total = (3 * ONNX_INPUT_SIZE * ONNX_INPUT_SIZE) as usize;
    let mut data = vec![114.0f32 / 255.0; total];
    let plane = (ONNX_INPUT_SIZE * ONNX_INPUT_SIZE) as usize;

    for y in 0..new_h {
        for x in 0..new_w {
            let pixel = resized.get_pixel(x, y);
            let dst_x = (x + px) as usize;
            let dst_y = (y + py) as usize;
            let idx = dst_y * ONNX_INPUT_SIZE as usize + dst_x;
            data[idx] = pixel[0] as f32 / 255.0;
            data[plane + idx] = pixel[1] as f32 / 255.0;
            data[2 * plane + idx] = pixel[2] as f32 / 255.0;
        }
    }

    (data, scale, px as f32, py as f32)
}

fn detect_tooltip_onnx(
    session: &mut Session,
    img: &DynamicImage,
) -> Result<Option<Bbox>, Box<dyn Error>> {
    let (orig_w, orig_h) = (img.width(), img.height());
    let (input_data, scale, pad_x, pad_y) = preprocess_for_yolo(img);

    let s = ONNX_INPUT_SIZE as i64;
    let input_tensor = TensorRef::from_array_view((vec![1i64, 3, s, s], &*input_data))?;

    let outputs = session.run(ort::inputs![input_tensor])?;
    let (shape, data) = outputs["output0"].try_extract_tensor::<f32>()?;
    let num_detections = shape[2] as usize;

    let mut best_conf: f32 = 0.0;
    let mut best_bbox: Option<(f32, f32, f32, f32)> = None;

    for i in 0..num_detections {
        let conf = data[4 * num_detections + i];
        if conf > CONFIDENCE_THRESHOLD && conf > best_conf {
            best_conf = conf;
            let cx = data[i];
            let cy = data[num_detections + i];
            let w = data[2 * num_detections + i];
            let h = data[3 * num_detections + i];
            best_bbox = Some((cx, cy, w, h));
        }
    }

    let Some((cx, cy, bw, bh)) = best_bbox else {
        return Ok(None);
    };
    println!(
        "[ONNX] Best detection: conf={:.3}, cx={:.1}, cy={:.1}, w={:.1}, h={:.1}",
        best_conf, cx, cy, bw, bh
    );

    let x1 = ((cx - bw / 2.0) - pad_x) / scale;
    let y1 = ((cy - bh / 2.0) - pad_y) / scale;
    let x2 = ((cx + bw / 2.0) - pad_x) / scale;
    let y2 = ((cy + bh / 2.0) - pad_y) / scale;

    let x1 = x1.clamp(0.0, orig_w as f32 - 1.0) as u32;
    let y1 = y1.clamp(0.0, orig_h as f32 - 1.0) as u32;
    let x2 = x2.clamp(0.0, orig_w as f32 - 1.0) as u32;
    let y2 = y2.clamp(0.0, orig_h as f32 - 1.0) as u32;

    let w = x2.saturating_sub(x1);
    let h = y2.saturating_sub(y1);

    if w < 30 || h < 20 {
        println!("[ONNX] Detection too small ({}x{}), ignoring", w, h);
        return Ok(None);
    }

    Ok(Some((x1, y1, w, h)))
}

fn widen_to_text(screen: &DynamicImage, bbox: Bbox) -> Bbox {
    const MAX_ROUNDS: usize = 3;

    let (mut x, y, mut w, h) = bbox;
    let up = raising(screen, bbox);
    if up > 0 {
        println!(
            "[Tooltip] The top line runs past the detected box: raised by {} px",
            up
        );
    }
    let (y, h) = (y - up, h + up);
    for _ in 0..MAX_ROUNDS {
        let crop = screen.crop_imm(x, y, w, h).to_rgba8();
        let Some((height, spans)) = line_spans(&crop) else {
            break;
        };
        let ((mut left, mut right), cut) = widening_and_cut_of(crop.width(), height, &spans);
        let both = cut
            .as_ref()
            .map_or((0, 0), |cut| ends_on_screen(screen, (x, y, w, h), &spans, cut));
        let gaps = letter_gap_ends(screen, (x, y, w, h), height, &spans, cut.as_ref());
        left = left.max(both.0).max(gaps.0);
        right = right.max(both.1).max(gaps.1);
        if left == 0 && right == 0 {
            break;
        }
        let new_x = x.saturating_sub(left);
        let new_right = (x + w + right).min(screen.width());
        println!(
            "[Tooltip] A line runs past the detected box: widened by {} px on the left, {} px on the right",
            x - new_x,
            new_right - x - w
        );
        (x, w) = (new_x, new_right - new_x);
        if both == (0, 0) && gaps == (0, 0) {
            break;
        }
    }
    (x, y, w, h)
}

fn raising(screen: &DynamicImage, (x, y, w, h): Bbox) -> u32 {
    const MIN_HEIGHT: f32 = 0.7;
    const CENTERED: f32 = 0.25;
    const LOOK_UP: f32 = 3.5;
    const PITCH_TOLERANCE: f32 = 0.25;
    const MIN_LINES: usize = 3;

    let Some((height, spans)) = all_line_spans(&screen.crop_imm(x, y, w, h).to_rgba8()) else {
        return 0;
    };
    if spans.len() < MIN_LINES {
        return 0;
    }
    let mut centers: Vec<i64> = spans.iter().map(|(_, l, r)| (l + r) as i64).collect();
    centers.sort_unstable();
    let middle = centers[centers.len() / 2];
    let mut pitches: Vec<u32> = spans.windows(2).map(|p| p[1].0.top - p[0].0.top).collect();
    pitches.sort_unstable();
    let pitch = pitches[pitches.len() / 2] as f32;

    let look = ((pitch * LOOK_UP) as u32).min(y);
    let above = screen.crop_imm(x, y - look, w, h + look).to_rgba8();
    let Some((_, above)) = all_line_spans_at(&above, GRAY_TEXT_BRIGHTNESS) else {
        return 0;
    };
    let Some(first) = above.iter().position(|(line, _, _)| line.top >= look) else {
        return 0;
    };
    let is_tooltips = |(line, left, right): &LineSpan| {
        let tall = line.bottom - line.top >= (height as f32 * MIN_HEIGHT) as u32;
        let centered =
            ((left + right) as i64 - middle).abs() <= (2.0 * height as f32 * CENTERED) as i64;
        tall && centered
    };
    let mut top = above[first].0.top;
    for span in above[..first].iter().rev() {
        let off = (top - span.0.top) as f32 - pitch;
        if off.abs() > height as f32 * PITCH_TOLERANCE || !is_tooltips(span) {
            break;
        }
        top = span.0.top;
    }
    if top >= look {
        return 0;
    }
    let pad = (height as f32 * LINE_PAD).round() as u32;
    (look - top + pad).min(y)
}

struct CutBothSides {
    lines: Vec<(u32, u32, u32, u32)>,
    middle: i64,
    height: u32,
}

fn widening_and_cut_of(
    width: u32,
    height: u32,
    spans: &[LineSpan],
) -> ((u32, u32), Option<CutBothSides>) {
    const MIN_CUT: f32 = 0.4;
    const MIN_HEIGHT: f32 = 0.8;
    const WHOLE_END_CLEAR: f32 = 0.2;
    const MIN_LINES: usize = 3;
    const CENTERED: f32 = 0.25;

    let min_height = (height as f32 * MIN_HEIGHT) as u32;
    let spans: Vec<_> = spans
        .iter()
        .filter(|(line, _, _)| line.bottom - line.top >= min_height)
        .collect();
    if spans.len() < MIN_LINES {
        return ((0, 0), None);
    }
    let mut centers: Vec<i64> = spans.iter().map(|(_, l, r)| (l + r) as i64).collect();
    centers.sort_unstable();
    let middle = centers[centers.len() / 2];
    let min_cut = (height as f32 * MIN_CUT) as i64;
    let near_edge = (height as f32 * LINE_END_GAP) as i64;
    let clear = (height as f32 * WHOLE_END_CLEAR).round() as i64;
    let pad = (height as f32 * LINE_PAD).round() as i64;
    let centered = (2.0 * height as f32 * CENTERED) as i64;
    let last = width as i64 - 1;

    let mut widening = (0, 0);
    let mut cut_both = Vec::new();
    for (line, left, right) in &spans {
        let (left, right) = (*left as i64, *right as i64);
        let at_left = left <= near_edge && right <= last - clear;
        let at_right = right >= last - near_edge && left >= clear;
        let (whole_right, whole_left) = (middle - left, middle - right);
        if left < clear && right > last - clear {
            cut_both.push((line.top, line.bottom, left as u32, right as u32));
        } else if at_right && whole_right - last >= min_cut {
            widening.1 = widening.1.max((whole_right + pad - last) as u32);
        } else if at_left && -whole_left >= min_cut {
            widening.0 = widening.0.max((pad - whole_left) as u32);
        } else if (left + right - middle).abs() <= centered {
            if right == last && left >= clear {
                widening.1 = widening.1.max((min_cut + pad) as u32);
            } else if left == 0 && right <= last - clear {
                widening.0 = widening.0.max((min_cut + pad) as u32);
            }
        }
    }
    let cut = (!cut_both.is_empty()).then_some(CutBothSides {
        lines: cut_both,
        middle,
        height,
    });
    (widening, cut)
}

fn ends_on_screen(
    screen: &DynamicImage,
    (x, y, w, _): Bbox,
    spans: &[LineSpan],
    cut: &CutBothSides,
) -> (u32, u32) {
    const MAX_REACH: f32 = 15.0;
    const CENTERED: f32 = 0.25;
    const MIN_PAST: f32 = 0.4;
    const EDGE_CLEAR: f32 = 0.2;

    let height = cut.height as f32;
    let end_gap = (height * LINE_END_GAP).round() as u32;
    let reach = (height * MAX_REACH) as u32;
    let pad = (height * LINE_PAD).round() as i64;
    let centered = (2.0 * height * CENTERED) as i64;
    let min_past = (height * MIN_PAST) as i64;
    let middle = 2 * x as i64 + cut.middle;
    let (first, after) = (x.saturating_sub(reach), (x + w + reach).min(screen.width()));

    let mut widening = (0, 0);
    for &(top, bottom, crop_left, crop_right) in &cut.lines {
        let has_text = |sx: u32| {
            (y + top..y + bottom).any(|sy| {
                text_color(&screen.get_pixel(sx, sy), MIN_TEXT_BRIGHTNESS).is_some()
            })
        };
        let color = spans
            .iter()
            .find(|(line, _, _)| line.top == top)
            .and_then(|(line, _, _)| dominant_color(&line.colors));
        let has_own = |sx: u32| {
            (y + top..y + bottom).any(|sy| {
                let text = text_color(&screen.get_pixel(sx, sy), MIN_TEXT_BRIGHTNESS);
                text.is_some() && color.is_none_or(|color| text == Some(color))
            })
        };
        let mut left = x + crop_left;
        for sx in (first..left).rev() {
            if left - sx > end_gap {
                break;
            }
            if has_own(sx) {
                left = sx;
            }
        }
        let mut right = x + crop_right;
        for sx in right + 1..after {
            if sx - right > end_gap {
                break;
            }
            if has_own(sx) {
                right = sx;
            }
        }
        if left >= x && right < x + w {
            continue;
        }
        let left_open = first > 0 && left - first <= end_gap;
        let right_open = after < screen.width() && after - 1 - right <= end_gap;
        let (l, r) = (left as i64, right as i64);
        println!(
            "[Tooltip] The line at y {} runs past the box's sides: from x {} to {}",
            y + top,
            l,
            r
        );
        let (l, r, past) = match (left_open, right_open) {
            (true, true) => (l, r, None),
            (false, true) => (l, middle - l, Some(x as i64 - l)),
            (true, false) => (middle - r, r, Some(r + 1 - (x + w) as i64)),
            _ if (l + r - middle).abs() <= centered => (l, r, Some(i64::MAX)),
            _ if middle - 2 * l <= 2 * r - middle => (l, middle - l, Some(x as i64 - l)),
            _ => (middle - r, r, Some(r + 1 - (x + w) as i64)),
        };
        if past.is_none_or(|past| past < min_past) {
            println!("[Tooltip] Its ends can't be told, left as it is");
            continue;
        }
        let new_left = (l - pad).max(0) as u32;
        let new_right = (r + 1 + pad).min(screen.width() as i64) as u32;
        let edge_clear = ((height * EDGE_CLEAR).round() as u32).max(1);
        let at_new_edge = (new_left < x && (new_left..new_left + edge_clear).any(&has_text))
            || (new_right > x + w && (new_right - edge_clear..new_right).any(&has_text));
        if at_new_edge {
            println!("[Tooltip] Its ends can't be told from what it runs into, left as it is");
            continue;
        }
        widening.0 = widening.0.max(x.saturating_sub(new_left));
        widening.1 = widening.1.max(new_right.saturating_sub(x + w));
    }
    widening
}

fn letter_gap_ends(
    screen: &DynamicImage,
    (x, y, w, _): Bbox,
    height: u32,
    spans: &[LineSpan],
    cut: Option<&CutBothSides>,
) -> (u32, u32) {
    const NEAR_SIDE: f32 = LINE_PAD;
    const LETTER_GAP: f32 = 0.5;
    const MAX_REACH: f32 = 3.0;
    const MIN_HEIGHT: f32 = 0.8;
    const MARGIN: f32 = 0.25;

    let height = height as f32;
    let near = (height * NEAR_SIDE).round() as u32;
    let gap = (height * LETTER_GAP).round() as u32;
    let reach = (height * MAX_REACH) as u32;
    let pad = (height * LINE_PAD).round() as u32;
    let min_height = (height * MIN_HEIGHT) as u32;
    let margin = (height * MARGIN).round() as u32;
    let (first, after) = (x.saturating_sub(reach), (x + w + reach).min(screen.width()));

    let mut widening = (0, 0);
    for (line, left, right) in spans {
        let runs_into_both = cut.is_some_and(|cut| cut.lines.iter().any(|l| l.0 == line.top));
        if line.bottom - line.top < min_height || runs_into_both {
            continue;
        }
        let Some(color) = dominant_color(&line.colors) else {
            continue;
        };
        let has_text = |sx: u32| {
            (y + line.top..y + line.bottom).any(|sy| {
                text_color(&screen.get_pixel(sx, sy), MIN_TEXT_BRIGHTNESS) == Some(color)
            })
        };
        let (above, below) = (
            (y + line.top).saturating_sub(margin),
            (y + line.bottom + margin).min(screen.height()),
        );
        let in_margins = |sx: u32| {
            (above..y + line.top)
                .chain(y + line.bottom..below)
                .any(|sy| text_color(&screen.get_pixel(sx, sy), MIN_TEXT_BRIGHTNESS).is_some())
        };
        if (1..=near).contains(left) {
            let (mut end, mut taller) = (x + left, false);
            for sx in (first..end).rev() {
                if end - sx > gap {
                    break;
                }
                taller |= in_margins(sx);
                if has_text(sx) {
                    end = sx;
                }
            }
            if end < x {
                println!(
                    "[Tooltip] The line at y {} goes on past the box's left side through letter gaps: to x {}",
                    y + line.top,
                    end
                );
                if taller {
                    println!("[Tooltip] It runs into something taller than a line, left as it is");
                } else if first > 0 && end - first <= gap {
                    println!("[Tooltip] It is still going there, left as it is");
                } else {
                    widening.0 = widening.0.max(x - end.saturating_sub(pad));
                }
            }
        }
        if *right + near + 1 >= w && *right + 1 < w {
            let (mut end, mut taller) = (x + right, false);
            for sx in end + 1..after {
                if sx - end > gap {
                    break;
                }
                taller |= in_margins(sx);
                if has_text(sx) {
                    end = sx;
                }
            }
            if end >= x + w {
                println!(
                    "[Tooltip] The line at y {} goes on past the box's right side through letter gaps: to x {}",
                    y + line.top,
                    end
                );
                if taller {
                    println!("[Tooltip] It runs into something taller than a line, left as it is");
                } else if after < screen.width() && after - 1 - end <= gap {
                    println!("[Tooltip] It is still going there, left as it is");
                } else {
                    let new_right = (end + 1 + pad).min(screen.width());
                    widening.1 = widening.1.max(new_right - (x + w));
                }
            }
        }
    }
    widening
}

pub fn find_tooltip(session: &mut Session, img: &DynamicImage) -> Result<Option<Bbox>, Box<dyn Error>> {
    Ok(detect_tooltip_onnx(session, img)?.map(|detected| widen_to_text(img, detected)))
}

pub fn warm_up(session: &mut Session) -> Result<(), Box<dyn Error>> {
    detect_tooltip_onnx(session, &DynamicImage::new_rgba8(1920, 1080)).map(|_| ())
}

pub fn capture_primary_screen() -> Result<RgbaImage, Box<dyn Error>> {
    let screens = Screen::all()?;
    let screen = screens
        .iter()
        .find(|s| s.display_info.is_primary)
        .or(screens.first())
        .ok_or("No screen found")?;
    Ok(screen.capture()?)
}

pub fn cursor_position() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetPhysicalCursorPos;
    let mut point = POINT { x: 0, y: 0 };
    (unsafe { GetPhysicalCursorPos(&mut point) } != 0).then_some((point.x, point.y))
}

fn encode_jpeg(img: &image::DynamicImage) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut buffer = Vec::new();
    JpegEncoder::new_with_quality(&mut buffer, 80).encode_image(img)?;
    Ok(buffer)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TextColor {
    Neutral,
    Blue,
    Yellow,
    Gold,
    Green,
    Orange,
    Red,
}

const TEXT_COLORS: [(TextColor, [f32; 3]); 7] = [
    (TextColor::Neutral, [1.0, 1.0, 1.0]),
    (TextColor::Blue, [0.41, 0.41, 1.0]),
    (TextColor::Yellow, [1.0, 1.0, 0.39]),
    (TextColor::Gold, [1.0, 0.9, 0.6]),
    (TextColor::Green, [0.0, 1.0, 0.0]),
    (TextColor::Orange, [1.0, 0.66, 0.0]),
    (TextColor::Red, [1.0, 0.3, 0.3]),
];
const MIN_TEXT_BRIGHTNESS: u8 = 110;
const GRAY_TEXT_BRIGHTNESS: u8 = 95;
const MAX_COLOR_DISTANCE: f32 = 0.20;
const MIN_LINE_PIXELS: u32 = 40;
const MIN_LINE_HEIGHT: u32 = 8;
const TEXT_SEARCH_WIDTH: f32 = 0.6;

fn text_color(pixel: &image::Rgba<u8>, min_brightness: u8) -> Option<TextColor> {
    let [r, g, b, _] = pixel.0;
    let max = r.max(g).max(b);
    if max < min_brightness {
        return None;
    }
    let ratios = [r, g, b].map(|c| c as f32 / max as f32);
    TEXT_COLORS
        .iter()
        .map(|(color, reference)| {
            let distance = ratios
                .iter()
                .zip(reference)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f32>()
                .sqrt();
            (*color, distance)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .filter(|(_, distance)| *distance < MAX_COLOR_DISTANCE)
        .map(|(color, _)| color)
}

struct TextLine {
    top: u32,
    bottom: u32,
    colors: [u32; TEXT_COLORS.len()],
}

fn text_lines(img: &RgbaImage, min_brightness: u8) -> Vec<TextLine> {
    let margin = (img.width() as f32 * (1.0 - TEXT_SEARCH_WIDTH) / 2.0) as u32;
    let mut lines = Vec::new();
    let mut current = [0u32; TEXT_COLORS.len()];
    let mut height = 0;
    let mut top = 0;
    for y in 0..=img.height() {
        let mut row = [0u32; TEXT_COLORS.len()];
        if y < img.height() {
            for x in margin..img.width() - margin {
                if let Some(color) = text_color(img.get_pixel(x, y), min_brightness) {
                    row[TEXT_COLORS.iter().position(|(c, _)| *c == color).unwrap()] += 1;
                }
            }
        }
        if row.iter().sum::<u32>() > 0 {
            if height == 0 {
                top = y;
            }
            current
                .iter_mut()
                .zip(row)
                .for_each(|(total, n)| *total += n);
            height += 1;
        } else if height > 0 {
            let is_text = top > 0
                && height >= MIN_LINE_HEIGHT
                && current.iter().sum::<u32>() >= MIN_LINE_PIXELS;
            if is_text {
                lines.push(TextLine {
                    top,
                    bottom: y,
                    colors: current,
                });
            }
            current = [0; TEXT_COLORS.len()];
            height = 0;
        }
    }
    lines
}

pub(crate) fn line_boxes(img: &RgbaImage) -> Vec<LineBox> {
    let Some((height, spans)) = line_spans(img) else {
        return Vec::new();
    };
    spans
        .iter()
        .map(|(line, left, right)| {
            let bbox = line_box(img, height, (line.top, *left, *right));
            (bbox, dominant_color(&line.colors))
        })
        .collect()
}

type LineBox = (Bbox, Option<TextColor>);

fn line_box(img: &RgbaImage, height: u32, (top, left, right): (u32, u32, u32)) -> Bbox {
    let pad = (height as f32 * LINE_PAD).round() as u32;
    let x = left.saturating_sub(pad);
    let y = top.saturating_sub(pad);
    let w = (right + 1 + pad).min(img.width()) - x;
    let h = (top + height + pad).min(img.height()) - y;
    (x, y, w, h)
}

fn gray_name_boxes(img: &RgbaImage, read: &[ReadLine]) -> Option<(usize, Vec<LineBox>)> {
    let snapped = |line: &ReadLine| snap_split(&line.text).swap_remove(0);
    let first = (read.iter())
        .position(|line| !line.text.is_empty() && !snapped(line).starts_with("SELL VALUE: "))?;
    let fixed = is_fixed_line(&snapped(&read[first]));
    if !fixed && (read[first].color != Some(TextColor::Neutral) || names_base(&read[first].text)) {
        return None;
    }
    let (height, spans) = line_spans(img)?;
    if spans.len() != read.len() {
        return None;
    }
    let from = (read[..first].iter())
        .rposition(|line| !line.text.is_empty())
        .map_or(0, |above| spans[above].0.bottom);
    let to = if fixed {
        spans[first].0.top
    } else {
        spans.get(first + 1).map_or(img.height(), |next| next.0.top)
    };
    if to <= from {
        return None;
    }
    let band = image::imageops::crop_imm(img, 0, from, img.width(), to - from).to_image();
    let (_, found) = all_line_spans_at(&band, GRAY_TEXT_BRIGHTNESS)?;
    let boxes = (found.iter())
        .map(|(line, left, right)| {
            let bbox = line_box(img, height, (from + line.top, *left, *right));
            (bbox, dominant_color(&line.colors))
        })
        .collect();
    Some((first, boxes))
}

type LineSpan = (TextLine, u32, u32);

const LINE_PAD: f32 = 0.35;
const LINE_END_GAP: f32 = 1.5;

fn line_spans(img: &RgbaImage) -> Option<(u32, Vec<LineSpan>)> {
    let (height, mut spans) = all_line_spans(img)?;
    if let Some(rule) = hints_rule(img, height, &spans) {
        spans.retain(|(line, _, _)| line.top < rule);
    }
    Some((height, spans))
}

fn all_line_spans(img: &RgbaImage) -> Option<(u32, Vec<LineSpan>)> {
    all_line_spans_at(img, MIN_TEXT_BRIGHTNESS)
}

fn all_line_spans_at(img: &RgbaImage, min_brightness: u8) -> Option<(u32, Vec<LineSpan>)> {
    let lines = text_lines(img, min_brightness);
    let mut heights: Vec<u32> = lines.iter().map(|l| l.bottom - l.top).collect();
    heights.sort_unstable();
    let &height = heights.get(heights.len() / 2)?;
    let end_gap = (height as f32 * LINE_END_GAP).round() as u32;
    let margin = (img.width() as f32 * (1.0 - TEXT_SEARCH_WIDTH) / 2.0) as u32;

    let spans = lines
        .into_iter()
        .filter_map(|line| {
            let has_text: Vec<bool> = (0..img.width())
                .map(|x| {
                    (line.top..line.bottom)
                        .any(|y| text_color(img.get_pixel(x, y), min_brightness).is_some())
                })
                .collect();
            let in_band = margin..img.width() - margin;
            let mut left = in_band.clone().find(|&x| has_text[x as usize])?;
            let mut right = in_band.rev().find(|&x| has_text[x as usize])?;
            while let Some(x) = (left.saturating_sub(end_gap)..left).find(|&x| has_text[x as usize])
            {
                left = x;
            }
            while let Some(x) = (right + 1..(right + 1 + end_gap).min(img.width()))
                .rev()
                .find(|&x| has_text[x as usize])
            {
                right = x;
            }
            Some((line, left, right))
        })
        .collect();
    Some((height, spans))
}

struct RuleBrightness<'a> {
    img: &'a RgbaImage,
    rows: Vec<std::cell::OnceCell<RuleRow>>,
}

struct RuleRow {
    any: Vec<u8>,
    gray: Vec<u8>,
    lit: usize,
}

const RULE_MIN_BRIGHTNESS: u8 = 30;

impl<'a> RuleBrightness<'a> {
    fn new(img: &'a RgbaImage) -> Self {
        RuleBrightness {
            img,
            rows: (0..img.height())
                .map(|_| std::cell::OnceCell::new())
                .collect(),
        }
    }

    fn row(&self, y: u32) -> &RuleRow {
        const MAX_SPREAD: u8 = 30;
        self.rows[y as usize].get_or_init(|| {
            let width = self.img.width() as usize;
            let pixels = &self.img.as_raw().as_chunks::<4>().0[y as usize * width..][..width];
            let (mut any, mut gray) = (Vec::with_capacity(width), Vec::with_capacity(width));
            for pixel in pixels {
                let (max, min) = (
                    pixel[0].max(pixel[1]).max(pixel[2]),
                    pixel[0].min(pixel[1]).min(pixel[2]),
                );
                any.push(max);
                gray.push(if max - min <= MAX_SPREAD { max } else { 0 });
            }
            let lit = gray.iter().filter(|&&v| v >= RULE_MIN_BRIGHTNESS).count();
            RuleRow { any, gray, lit }
        })
    }
}

fn hints_rule(img: &RgbaImage, height: u32, spans: &[LineSpan]) -> Option<u32> {
    if spans.len() < 3 {
        return None;
    }
    let brightness = RuleBrightness::new(img);
    rule_runs(img, &brightness, height, spans)
        .find(RuleRun::is_rule)
        .map(|run| run.top)
}

#[derive(Clone, Copy, Debug)]
struct RuleRun {
    top: u32,
    length: f32,
    density: f32,
    off_center: f32,
    pitch: f32,
}

impl RuleRun {
    fn is_rule(&self) -> bool {
        const MIN_LENGTH: f32 = 0.8;
        const MAX_OFF_CENTER: f32 = 0.2;
        const MIN_DENSITY: f32 = 0.93;
        const OFF_PITCH: std::ops::RangeInclusive<f32> = 0.2..=0.8;
        self.length >= MIN_LENGTH
            && self.density >= MIN_DENSITY
            && self.off_center <= MAX_OFF_CENTER
            && self.pitch > 1.0
            && OFF_PITCH.contains(&self.pitch.fract())
    }
}

fn rule_runs<'a>(
    img: &'a RgbaImage,
    brightness: &'a RuleBrightness<'a>,
    height: u32,
    spans: &'a [LineSpan],
) -> impl Iterator<Item = RuleRun> + 'a {
    const MAX_ROWS: u32 = 3;
    const MAX_THICKNESS: f32 = 0.2;
    let max_rows = MAX_ROWS.max((height as f32 * MAX_THICKNESS) as u32);
    let middle = lines_middle(spans);
    let second_bottom = spans.get(1).map_or(img.height(), |(l, _, _)| l.bottom);
    let in_line = |y: u32| spans.iter().any(|(l, _, _)| (l.top..l.bottom).contains(&y));
    (second_bottom..img.height())
        .flat_map(move |top| {
            (1..=max_rows)
                .take_while(move |rows| !in_line(top + rows - 1))
                .map(move |rows| (top, rows))
        })
        .filter_map(move |(top, rows)| rule_run(img, brightness, height, spans, middle?, top, rows))
}

fn lines_middle(spans: &[LineSpan]) -> Option<u32> {
    let mut centers: Vec<u32> = spans.iter().map(|(_, l, r)| l + r).collect();
    centers.sort_unstable();
    Some(*centers.get(centers.len() / 2)? / 2)
}

fn rule_run(
    img: &RgbaImage,
    brightness: &RuleBrightness<'_>,
    height: u32,
    spans: &[LineSpan],
    middle: u32,
    top: u32,
    rows: u32,
) -> Option<RuleRun> {
    const MIN_LINES_ABOVE: usize = 2;
    const MIN_CONTRAST: u8 = 20;
    const TEXT_WIDTH: f32 = 0.75;

    let above = &spans[..spans.partition_point(|(l, _, _)| l.bottom <= top)];
    let below = spans.get(spans.partition_point(|(l, _, _)| l.top < top + rows))?;
    if above.len() < MIN_LINES_ABOVE {
        return None;
    }
    let (over, under) = (top.checked_sub(2)?, top + rows + 1);
    if under >= img.height() {
        return None;
    }
    let mut widths: Vec<u32> = above.iter().map(|(_, l, r)| r - l + 1).collect();
    widths.sort_unstable();
    let text_width = widths[((widths.len() - 1) as f32 * TEXT_WIDTH) as usize];
    let lit: usize = (top..top + rows).map(|y| brightness.row(y).lit).sum();
    if lit * 2 < text_width as usize {
        return None;
    }
    let (over, under) = (&brightness.row(over).any, &brightness.row(under).any);
    let run: Vec<&[u8]> = (top..top + rows)
        .map(|y| brightness.row(y).gray.as_slice())
        .collect();
    let is_rule = |x: usize| {
        let rule = run.iter().map(|row| row[x]).max().unwrap_or(0);
        rule >= RULE_MIN_BRIGHTNESS && rule >= over[x].max(under[x]).saturating_add(MIN_CONTRAST)
    };
    let max_gap = height as usize;
    let mut best: Option<(usize, usize, usize)> = None;
    let mut current: Option<(usize, usize, usize)> = None;
    for x in (0..img.width() as usize).filter(|&x| is_rule(x)) {
        let (left, count) = match current {
            Some((left, right, count)) if x - right <= max_gap + 1 => (left, count + 1),
            _ => (x, 1),
        };
        current = Some((left, x, count));
        if best.is_none_or(|(l, r, _)| r - l < x - left) {
            best = current;
        }
    }
    let (left, right, count) = best?;
    let length = (right - left + 1) as f32;
    let mut pitches: Vec<u32> = above.windows(2).map(|w| w[1].0.top - w[0].0.top).collect();
    pitches.sort_unstable();
    let pitch = pitches[pitches.len() / 2].max(1);
    Some(RuleRun {
        top,
        length: length / text_width as f32,
        density: count as f32 / length,
        off_center: ((left + right) as f32 / 2.0 - middle as f32).abs() / length,
        pitch: (below.0.top - above.last()?.0.top) as f32 / pitch as f32,
    })
}

fn dominant_color(line: &[u32]) -> Option<TextColor> {
    let total: u32 = line.iter().sum();
    let (index, &count) = line.iter().enumerate().max_by_key(|(_, n)| **n)?;
    (count * 10 >= total * 6).then_some(TEXT_COLORS[index].0)
}

#[derive(Clone, Copy, Debug)]
struct NameColors {
    name: TextColor,
    runeword_layout: bool,
}

fn read_name_colors(read: &[ReadLine]) -> Option<NameColors> {
    colors_of_top_lines(
        (read.iter())
            .filter(|line| !line.text.is_empty())
            .skip_while(|line| snap_split(&line.text)[0].starts_with("SELL VALUE: "))
            .take(4)
            .map(|line| line.color)
            .collect(),
    )
}

fn colors_of_top_lines(lines: Vec<Option<TextColor>>) -> Option<NameColors> {
    let gold = |i: usize| lines.get(i) == Some(&Some(TextColor::Gold));
    let golds = (0..lines.len()).take_while(|&i| gold(i)).count();
    Some(NameColors {
        name: (*lines.first()?)?,
        runeword_layout: golds > 0
            && lines.get(golds) == Some(&Some(TextColor::Neutral))
            && gold(golds + 1),
    })
}

fn rarity_from_colors(colors: NameColors) -> Option<&'static str> {
    match colors.name {
        TextColor::Neutral => Some("Normal"),
        TextColor::Blue => Some("Magic"),
        TextColor::Yellow => Some("Rare"),
        TextColor::Green => Some("Set"),
        TextColor::Gold if colors.runeword_layout => Some("Runeword"),
        TextColor::Gold => Some("Unique"),
        TextColor::Orange => Some("Crafted"),
        TextColor::Red => None,
    }
}

struct Identity {
    rarity: Option<&'static str>,
    known: Option<&'static KnownItem>,
}

fn identify(colors: Option<NameColors>, ocr_lines: &[String]) -> Identity {
    let Some(colors) = colors else {
        return Identity {
            rarity: None,
            known: None,
        };
    };
    let color_rarity = rarity_from_colors(colors);
    let known = match colors.name {
        TextColor::Gold if colors.runeword_layout => {
            catalog::identify(ocr_lines, &["unique", "runeword"], Some("runeword"))
        }
        TextColor::Gold => catalog::identify(ocr_lines, &["unique", "runeword"], Some("unique"))
            .or_else(|| catalog::identify_by_base(ocr_lines, &["unique"])),
        TextColor::Green => catalog::identify(ocr_lines, &["set"], None)
            .or_else(|| catalog::identify_by_base(ocr_lines, &["set"])),
        TextColor::Orange => catalog::identify(ocr_lines, &["rune"], None),
        _ => None,
    };
    Identity {
        rarity: known.map(KnownItem::rarity_label).or(color_rarity),
        known,
    }
}

impl Identity {
    fn describe(&self) -> String {
        match (self.known, self.rarity) {
            (Some(item), _) => format!(
                "{} {} ({}{}), from the catalog",
                item.rarity_label(),
                item.name,
                item.catalog_id,
                item.id
                    .map_or(String::new(), |id| format!(", table id {}", id)),
            ),
            (None, Some(rarity)) => {
                format!("{}, from the name color (name not in the list)", rarity)
            }
            (None, None) => "unclear".to_string(),
        }
    }
}

fn fixed_lines() -> &'static [Regex; 5] {
    static FIXED: OnceLock<[Regex; 5]> = OnceLock::new();
    FIXED.get_or_init(|| {
        [
            r"^DEFENSE: (\d+)$",
            r"^(?:ONE-HAND|TWO-HAND|THROW) DAMAGE: (\d+ TO \d+)$",
            r"^.+ CLASS - (.+) ATTACK SPEED$",
            r"^REQUIRED LEVEL: (\d+)$",
            r"^(?:DURABILITY|REQUIRED STRENGTH|REQUIRED DEXTERITY|CHANCE TO BLOCK|QUANTITY|BELT SIZE): |^\(\w+ ONLY\)$|^(?:CAN BE INSERTED INTO SOCKETED ITEMS|KEEP IN INVENTORY TO GAIN BONUS|INSERT SCROLLS|SHIFT \+ LEFT CLICK TO UNSTACK)$|^RIGHT CLICK TO",
        ]
        .map(|p| Regex::new(p).unwrap())
    })
}

fn is_fixed_line(line: &str) -> bool {
    fixed_lines().iter().any(|re| re.is_match(line)) || stash_hints().is_match(line)
}

fn stash_hints() -> &'static Regex {
    static HINTS: OnceLock<Regex> = OnceLock::new();
    HINTS.get_or_init(|| {
        Regex::new(r"^HOLD SHIFT TO COMPARE$|^(?:SHIFT|CTRL) \+ LEFT CLICK TO ").unwrap()
    })
}

fn local_item(known: &KnownItem, lines: &[String]) -> D2Item {
    let base_item = known.base.clone().or_else(|| {
        let at = lines
            .iter()
            .position(|l| l.eq_ignore_ascii_case(&known.name))?;
        let line = lines.get(at + 1)?;
        let base = site::get()?.base_named(line)?;
        Some(base.name.clone())
    });
    let header: Vec<String> = [Some(&known.name), base_item.as_ref()]
        .into_iter()
        .flatten()
        .map(|n| n.to_uppercase())
        .collect();
    let recipe = format!("'{}'", known.runes.concat().to_uppercase());
    let is_header = |line: &String| {
        line.starts_with("SELL VALUE: ") || header.contains(line) || *line == recipe
    };

    let mut item = D2Item {
        name: known.name.clone(),
        rarity: known.rarity_label().to_string(),
        base_item,
        required_level: None,
        stats: Vec::new(),
        damage: None,
        speed: None,
        defense: None,
        rolls: Vec::new(),
        defense_roll: None,
        defense_base: None,
        base_defense: None,
        superior_ed: None,
        max_sockets: None,
        base_tier: None,
        catalog_id: None,
        filler: None,
    };
    read_lines(&mut item, lines, is_header, true);
    let on_item = known.on_item(&item.stats, item.base_item.as_deref());
    item.rolls = on_item.iter().map(|line| line.roll).collect();
    item.filler = crate::filler::read(
        known,
        &item.stats,
        &on_item,
        item.base_item.as_deref(),
        crate::filler::quoted_line(lines),
    );
    item.catalog_id = Some(known.catalog_id.clone());
    item.base_tier = base_tier(item.base_item.as_deref());
    if item.rarity == "Runeword" {
        item.superior_ed = superior_ed(&item, &on_item);
        item.base_defense = runeword_base_defense(&item, lines);
    }
    if matches!(item.rarity.as_str(), "Unique" | "Set")
        && let Some(base) = (item.base_item.as_deref()).and_then(|b| site::get()?.base_named(b))
        && let Some(range) = site::base_defense(base)
    {
        item.defense_roll = armor_defense_roll(&item, range, lines, |i| on_item[i].found);
    }
    item
}

fn base_tier(base: Option<&str>) -> Option<String> {
    let base = site::get()?.base_named(base?)?;
    base.tier.as_deref().map(title_case)
}

fn superior_ed(item: &D2Item, on_item: &[OnItem]) -> Option<u32> {
    site::get()?;
    (item.stats.iter().zip(on_item))
        .find(|(stat, line)| !line.found && defense_number(stat, ENHANCED_DEFENSE).is_some())
        .and_then(|(stat, _)| defense_number(stat, ENHANCED_DEFENSE))
}

fn runeword_base_defense(item: &D2Item, lines: &[String]) -> Option<StatRoll> {
    let total = item.defense?;
    let base = site::get()?.base_named(item.base_item.as_deref()?)?;
    let (min, max) = site::base_defense(base)?;
    let ethereal = lines.iter().any(|l| l.starts_with("ETHEREAL ("));
    let eth = |d: u32| if ethereal { d * 3 / 2 } else { d };
    let number = |suffix: &str| -> u32 {
        (item.stats.iter())
            .filter_map(|s| defense_number(s, suffix))
            .sum()
    };
    let (flat, percent) = (number(FLAT_DEFENSE), number(ENHANCED_DEFENSE));
    let roll = |value| StatRoll {
        value,
        min: eth(min),
        max: eth(max),
        span: (0, 0),
        best: None,
    };
    if item.superior_ed.is_some() {
        let adds_up = enhanced_defense(eth(max + 1), percent, flat) == total;
        return adds_up.then(|| roll(eth(max)));
    }
    let top = if percent > 0 { eth(max + 1) } else { eth(max) };
    (eth(min)..=top)
        .find(|&b| enhanced_defense(b, percent, flat) == total)
        .map(roll)
}

const ENHANCED_DEFENSE: &str = "% Enhanced Defense";
const FLAT_DEFENSE: &str = " Defense";

fn defense_number(line: &str, suffix: &str) -> Option<u32> {
    line.strip_prefix('+')?.strip_suffix(suffix)?.parse().ok()
}

impl D2Item {
    pub fn is_superior_ed(&self, stat: &str) -> bool {
        (self.superior_ed).is_some_and(|ed| defense_number(stat, ENHANCED_DEFENSE) == Some(ed))
    }
}

fn enhanced_defense(base: u32, percent: u32, flat: u32) -> u32 {
    base * (100 + percent) / 100 + flat
}

fn armor_defense_roll(
    item: &D2Item,
    (min, max): (u32, u32),
    lines: &[String],
    fixed: impl Fn(usize) -> bool,
) -> Option<StatRoll> {
    let value = item.defense?;
    let ethereal = lines.iter().any(|l| l.starts_with("ETHEREAL ("));
    let eth = |d: u32| if ethereal { d * 3 / 2 } else { d };
    let mut percent = None;
    let mut flat = None;
    for (i, stat) in item.stats.iter().enumerate() {
        if (stat.to_uppercase()).ends_with("DEFENSE (BASED ON CHARACTER LEVEL)") {
            return None;
        }
        let (sum, number) = match defense_number(stat, ENHANCED_DEFENSE) {
            Some(number) => (&mut percent, number),
            None => match defense_number(stat, FLAT_DEFENSE) {
                Some(number) => (&mut flat, number),
                None => continue,
            },
        };
        let (low, high) = match item.rolls.get(i).copied().flatten() {
            Some(roll) if roll.value == number && (roll.min..=roll.max).contains(&number) => {
                (roll.min, roll.max)
            }
            None if fixed(i) => (number, number),
            _ => return None,
        };
        let (v, l, h) = sum.unwrap_or((0, 0, 0));
        *sum = Some((v + number, l + low, h + high));
    }
    let flat = flat.unwrap_or((0, 0, 0));
    let (low, high) = match percent {
        Some(percent) => {
            let base = eth(max + 1);
            let with = |percent, flat| enhanced_defense(base, percent, flat);
            if with(percent.0, flat.0) != value {
                return None;
            }
            (with(percent.1, flat.1), with(percent.2, flat.2))
        }
        None => {
            if !(eth(min)..=eth(max)).contains(&value.checked_sub(flat.0)?) {
                return None;
            }
            (eth(min) + flat.1, eth(max) + flat.2)
        }
    };
    (low < high).then_some(StatRoll {
        value,
        min: low,
        max: high,
        span: (0, 0),
        best: None,
    })
}

struct NamedBase {
    name: String,
    defense: Option<(u32, u32)>,
    sockets: u32,
}

fn base_in(name: &str) -> Option<NamedBase> {
    let site = site::get();
    let catalog = site.and_then(|site| site.base_in(name));
    let in_catalog = |other: &str| {
        (site.and_then(|site| site.base_in(other)))
            .is_some_and(|item| item.name.eq_ignore_ascii_case(other))
    };
    let other = lexicon::base_in(name).filter(|other| {
        catalog.is_none_or(|item| other.name.len() > item.name.len() && !in_catalog(&other.name))
    });
    match (catalog, other) {
        (_, Some(other)) => Some(NamedBase {
            name: other.name.clone(),
            defense: other.defense,
            sockets: other.sockets,
        }),
        (Some(item), None) => Some(NamedBase {
            name: item.name.clone(),
            defense: site::base_defense(item),
            sockets: site::most_sockets(item),
        }),
        (None, None) => None,
    }
}

fn names_base(line: &str) -> bool {
    snap_split(line).iter().any(|text| base_in(text).is_some())
}

pub fn local_unknown_item(rarity: Option<&str>, lines: &[String]) -> Option<D2Item> {
    let top: Vec<&String> = lines
        .iter()
        .filter(|l| !l.starts_with("SELL VALUE: "))
        .take_while(|l| !is_fixed_line(l))
        .take(2)
        .collect();
    let name = *top.first()?;
    let base_line = top.get(1).copied().filter(|line| {
        matches!(rarity, Some("Rare" | "Crafted" | "Unique" | "Set"))
            || base_in(line).is_some_and(|b| b.name.eq_ignore_ascii_case(line))
    });
    let cased = |line: &str| lexicon::display(line).unwrap_or_else(|| title_case(line));
    let base = base_in(base_line.unwrap_or(name));
    let special =
        base_line.is_none() && (base.as_ref()).is_some_and(|b| b.name.eq_ignore_ascii_case(name));
    let rarity = match rarity {
        Some("Unique" | "Set" | "Crafted") if special => Some("Misc"),
        rarity => rarity,
    };
    let base_item = match (base_line, &base) {
        (Some(line), _) => Some(cased(line)),
        (None, base) => base.as_ref().map(|b| b.name.clone()),
    };
    let mut item = D2Item {
        name: cased(name),
        rarity: rarity.unwrap_or("Unknown").to_string(),
        base_item,
        required_level: None,
        stats: Vec::new(),
        damage: None,
        speed: None,
        defense: None,
        rolls: Vec::new(),
        defense_roll: None,
        defense_base: None,
        base_defense: None,
        superior_ed: None,
        max_sockets: None,
        base_tier: None,
        catalog_id: None,
        filler: None,
    };
    let is_header =
        |line: &String| line.starts_with("SELL VALUE: ") || line == name || base_line == Some(line);
    read_lines(&mut item, lines, is_header, false);
    item.base_tier = base_tier(item.base_item.as_deref());

    match (rarity, &item.base_item) {
        (Some("Magic"), Some(base)) => item.rolls = affixes::magic_rolls(base, name, &item.stats),
        (Some("Normal"), Some(base)) => item.rolls = affixes::normal_rolls(base, name, &item.stats),
        _ => {}
    }

    if let (Some(base), Some("Normal")) = (&base, rarity) {
        item.max_sockets = (base.sockets > 0).then_some(base.sockets);
        if let (Some((min, max)), Some(value)) = (base.defense, item.defense) {
            let ethereal = lines.iter().any(|l| l.starts_with("ETHEREAL ("));
            let eth = |d: u32| if ethereal { d * 3 / 2 } else { d };
            let superior = name.eq_ignore_ascii_case(&format!("Superior {}", base.name));
            let enhanced = (item.stats.iter().zip(&item.rolls))
                .find(|(line, _)| line.ends_with("Enhanced Defense"))
                .and_then(|(_, roll)| *roll)
                .filter(|_| superior);
            let roll = |min, max| StatRoll {
                value,
                min,
                max,
                span: (0, 0),
                best: None,
            };
            match enhanced {
                Some(ed) => {
                    let with = |percent| enhanced_defense(eth(max + 1), percent, 0);
                    if with(ed.value) == value {
                        item.defense_roll = Some(roll(with(ed.min), with(ed.max)));
                        item.defense_base = Some(eth(max + 1));
                    }
                }
                None if superior || base.name.eq_ignore_ascii_case(name) => {
                    item.defense_roll = Some(roll(eth(min), eth(max)));
                }
                None => {}
            }
        }
    }
    if let (Some((min, max)), Some("Magic" | "Rare" | "Crafted" | "Unique" | "Set")) =
        (base.as_ref().and_then(|b| b.defense), rarity)
    {
        item.defense_roll = armor_defense_roll(&item, (min, max), lines, |_| false);
    }
    Some(item)
}

fn unknown_item(rarity: Option<&str>, lines: &[String]) -> Result<D2Item, &'static str> {
    const NOTHING: &str = "No text could be read on the tooltip.";
    const NO_NAME: &str = "The item's name could not be read on the tooltip.";
    if lines.is_empty() {
        return Err(NOTHING);
    }
    let read = local_unknown_item(rarity, lines);
    if rarity != Some("Normal") || read.as_ref().is_some_and(|item| item.base_item.is_some()) {
        return read.ok_or(NO_NAME);
    }
    let Some(base) = base_by_numbers(lines) else {
        return read.ok_or(NO_NAME);
    };
    let at = (lines.iter())
        .position(|l| !l.starts_with("SELL VALUE: "))
        .unwrap_or(lines.len());
    let misread = read.is_some().then(|| &lines[at]);
    let named = |name: &str| {
        let mut named = lines.to_vec();
        match misread {
            Some(_) => named[at] = name.to_uppercase(),
            None => named.insert(at, name.to_uppercase()),
        }
        local_unknown_item(rarity, &named).ok_or(NO_NAME)
    };
    let mut item = named(&base)?;
    let superior = format!("Superior {}", base);
    let plain = affixes::normal_rolls(&base, &base, &item.stats);
    let as_superior = affixes::normal_rolls(&base, &superior, &item.stats);
    if (plain.iter().zip(&as_superior)).any(|(plain, superior)| plain.is_none() && superior.is_some()) {
        item = named(&superior)?;
    }
    match misread {
        Some(line) => println!(
            "[Identify] Base {} from its stats (name line read as {:?})",
            item.name, line
        ),
        None => println!(
            "[Identify] Base {} from its stats (no name line read)",
            item.name
        ),
    }
    Ok(item)
}

fn base_by_numbers(lines: &[String]) -> Option<String> {
    static NUMBERS: OnceLock<[Regex; 5]> = OnceLock::new();
    let [required, damage, class, defense, enhanced] = NUMBERS.get_or_init(|| {
        [
            r"^REQUIRED (STRENGTH|DEXTERITY|LEVEL): (\d+)$",
            r"^(ONE-HAND|TWO-HAND|THROW) DAMAGE: (\d+) TO (\d+)$",
            r"^\((\w+) ONLY\)$",
            r"^DEFENSE: (\d+)$",
            r"^\+(\d+)% ENHANCED (DEFENSE|DAMAGE)$",
        ]
        .map(|p| Regex::new(p).unwrap())
    });
    let mut numbers = site::BaseNumbers::default();
    for line in lines {
        if let Some(c) = required.captures(line) {
            let n = c[2].parse().ok()?;
            match &c[1] {
                "STRENGTH" => numbers.strength = n,
                "DEXTERITY" => numbers.dexterity = n,
                _ => numbers.level = n,
            }
        } else if let Some(c) = damage.captures(line) {
            let hand = match &c[1] {
                "ONE-HAND" => "oneHand",
                "TWO-HAND" => "twoHand",
                _ => "throw",
            };
            numbers.damage.push((hand, c[2].parse().ok()?, c[3].parse().ok()?));
        } else if let Some(c) = class.captures(line) {
            numbers.class = Some(c[1].to_lowercase());
        } else if let Some(c) = defense.captures(line) {
            numbers.defense = c[1].parse().ok();
        } else if let Some(c) = enhanced.captures(line) {
            let percent = c[1].parse().ok();
            match &c[2] {
                "DEFENSE" => numbers.enhanced_defense = percent,
                _ => numbers.enhanced_damage = percent,
            }
        } else if line.starts_with("ETHEREAL (") {
            numbers.ethereal = true;
        }
    }
    Some(site::get()?.base_by_numbers(&numbers)?.name.clone())
}

fn title_case(line: &str) -> String {
    let words = line.split(' ').enumerate().map(|(i, word)| {
        let lower = word.to_lowercase();
        if i > 0 && (lower == "of" || lower == "the") {
            return lower;
        }
        let mut chars = lower.chars();
        chars
            .next()
            .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
    });
    words.collect::<Vec<_>>().join(" ")
}

fn read_lines(
    item: &mut D2Item,
    lines: &[String],
    is_header: impl Fn(&String) -> bool,
    names_end_stats: bool,
) {
    let [defense, damage, speed, level, other] = fixed_lines();
    let first = |re: &Regex, line: &str| re.captures(line).map(|c| c[1].to_string());
    let mut in_header = true;
    for line in lines {
        let fixed = if let Some(n) = first(defense, line) {
            item.defense = n.parse().ok();
            true
        } else if let Some(d) = first(damage, line) {
            item.damage = Some(match item.damage.take() {
                Some(one_hand) => format!("{}, {}", one_hand, d.to_lowercase()),
                None => d.to_lowercase(),
            });
            true
        } else if let Some(s) = first(speed, line) {
            let words = s
                .split(' ')
                .filter(|w| !w.is_empty())
                .map(|w| w[..1].to_string() + &w[1..].to_lowercase());
            item.speed = Some(words.collect::<Vec<_>>().join(" "));
            true
        } else if let Some(n) = first(level, line) {
            item.required_level = n.parse().ok();
            true
        } else {
            other.is_match(line)
        };
        if fixed {
            in_header = false;
        } else if in_header || is_header(line) || stash_hints().is_match(line) || !has_letter(line) {
            continue;
        } else if names_end_stats && !item.stats.is_empty() && lexicon::is_name(line) {
            break;
        } else {
            item.stats.push(line.clone());
        }
    }
    if in_header {
        item.stats = (lines.iter())
            .filter(|l| !is_header(l) && !stash_hints().is_match(l) && has_letter(l))
            .cloned()
            .collect();
    }
    let catalog = stat_text::display(&item.stats);
    for (stat, catalog) in item.stats.iter_mut().zip(catalog) {
        if let Some(cased) = lexicon::display(stat).or(catalog) {
            *stat = cased;
        }
    }
}

fn has_letter(line: &str) -> bool {
    line.bytes().any(|b| b.is_ascii_alphabetic())
}

fn read_tooltip(reader: &mut LineReader, img: &RgbaImage) -> Result<Vec<ReadLine>, Box<dyn Error>> {
    let mut read = reader.read_lines(img)?;
    let Some((at, boxes)) = gray_name_boxes(img, &read) else {
        return Ok(read);
    };
    let mut found = Vec::new();
    for (bbox, color) in boxes {
        let (x, y, w, h) = bbox;
        let text = reader.read_line(image::imageops::crop_imm(img, x, y, w, h).to_image())?;
        if !text.is_empty() {
            found.push(ReadLine { text, bbox, color });
        }
    }
    put_gray_name(&mut read, at, found);
    Ok(read)
}

fn put_gray_name(read: &mut Vec<ReadLine>, at: usize, found: Vec<ReadLine>) {
    if is_fixed_line(&snap_split(&read[at].text)[0]) {
        for line in &found {
            println!("[OCR] A dim line above the first fixed line, read again: {:?}", line.text);
        }
        read.splice(at..at, found);
        return;
    }
    let (_, top, _, height) = read[at].bbox;
    let same_row = |line: &ReadLine| line.bbox.1.abs_diff(top) < height / 2;
    if let Some(name) = found
        .into_iter()
        .find(|line| same_row(line) && names_base(&line.text))
    {
        println!("[OCR] A gray name read again: {:?} -> {:?}", read[at].text, name.text);
        read[at] = name;
    }
}

fn snapped_lines(read: &[ReadLine]) -> Snapped {
    let own = own_lines(read);
    let left_out = (read[own.len()..].iter())
        .filter(|line| !line.text.is_empty())
        .map(|line| line.text.clone())
        .collect();
    let in_doubt = if own.len() < read.len() {
        (own.iter().rev())
            .filter(|line| !line.text.is_empty())
            .take_while(|line| line.color.is_none())
            .map(|line| snap_split(&line.text).len())
            .sum()
    } else {
        0
    };
    let lines = (own.iter())
        .filter(|line| !line.text.is_empty())
        .flat_map(|line| {
            let snapped = snap_split(&line.text);
            if snapped != [line.text.as_str()] {
                println!("[OCR] Snapped {:?} to {:?}", line.text, snapped);
            }
            snapped
        })
        .collect();
    Snapped {
        lines,
        in_doubt,
        left_out,
    }
}

struct Snapped {
    lines: Vec<String>,
    in_doubt: usize,
    left_out: Vec<String>,
}

impl Snapped {
    fn identify(self, colors: Option<NameColors>) -> (Identity, Vec<String>) {
        let Snapped {
            mut lines,
            in_doubt,
            mut left_out,
        } = self;
        let identity = identify(colors, &lines);
        if in_doubt > 0
            && let Some(known) = identity.known
        {
            let bonuses = known.set_bonuses_at_end(&lines, in_doubt);
            left_out.splice(0..0, lines.split_off(lines.len() - bonuses));
        }
        if !left_out.is_empty() {
            println!("[OCR] Left out below the set item's own lines: {:?}", left_out);
        }
        (identity, lines)
    }
}

fn own_lines(read: &[ReadLine]) -> &[ReadLine] {
    let mut lines = (read.iter().enumerate())
        .filter(|(_, line)| !line.text.is_empty())
        .skip_while(|(_, line)| snap_split(&line.text)[0].starts_with("SELL VALUE: "))
        .peekable();
    let green = |line: &ReadLine| line.color == Some(TextColor::Green);
    if !lines.peek().is_some_and(|(_, name)| green(name)) {
        return read;
    }
    let end = (lines.skip_while(|(_, line)| green(line)))
        .find(|(_, line)| green(line) || line.color == Some(TextColor::Gold))
        .map_or(read.len(), |(at, _)| at);
    &read[..end]
}

fn snap_split(text: &str) -> Vec<String> {
    static BOTH: OnceLock<Regex> = OnceLock::new();
    let both = BOTH.get_or_init(|| Regex::new(r"^(.+?)[,.]? *([A-Z0-9]+ ?\(\d+\))$").unwrap());
    static SOCKETED: OnceLock<Regex> = OnceLock::new();
    let socketed = SOCKETED.get_or_init(|| Regex::new(r"^SOCKETED \(\d+\)$").unwrap());
    if let Some(c) = both.captures(text) {
        let (ethereal, sockets) = (lexicon::snap(&c[1]), lexicon::snap(&c[2]));
        if ethereal == "ETHEREAL (CANNOT BE REPAIRED)" && socketed.is_match(&sockets) {
            return vec![ethereal, sockets];
        }
    }
    vec![lexicon::snap(text)]
}

pub struct Capture {
    pub crop: RgbaImage,
    pub lines: Vec<ReadLine>,
    pub item_patch: Option<crate::looks::ItemPatch>,
}

pub enum Captured {
    Item(Bbox, Box<D2Item>),
    Nothing,
}

fn is_orb_label(lines: &[String]) -> bool {
    static ORB: OnceLock<Regex> = OnceLock::new();
    let orb = ORB.get_or_init(|| Regex::new(r"(?i)^[a-z]+:? *[0-9]+ */ *[0-9]+ *$").unwrap());
    matches!(lines, [line] if orb.is_match(line))
}

#[allow(clippy::too_many_arguments)]
pub async fn capture_and_parse(
    ask_price: &dyn Fn(stata_client::PriceItem, Option<Vec<String>>),
    ask_currency: &dyn Fn(),
    ask_market: &dyn Fn(stata_client::PriceItem, Option<Vec<String>>),
    session: &mut Session,
    reader: &mut LineReader,
    on_captured: impl FnOnce(),
    on_detected: impl FnOnce(Bbox),
    on_read: impl FnOnce(Capture),
) -> Result<Captured, Box<dyn Error>> {
    let img = DynamicImage::ImageRgba8(capture_primary_screen()?);
    let cursor = cursor_position();
    let item_patch = cursor.and_then(|cursor| crate::looks::cut_patch(&img, cursor));
    on_captured();

    let started = std::time::Instant::now();
    let tooltip = find_tooltip(session, &img)?;
    let Some(bbox) = tooltip else {
        return Ok(Captured::Nothing);
    };
    let (x, y, w, h) = bbox;
    println!(
        "Tooltip found in {} ms! Coords: x:{} y:{} w:{} h:{}",
        started.elapsed().as_millis(),
        x,
        y,
        w,
        h
    );
    on_detected(bbox);

    let cropped = img.crop_imm(x, y, w, h);
    let buffer = encode_jpeg(&cropped)?;
    crate::captures::save(&buffer);

    let decoded = image::load_from_memory(&buffer)?.to_rgba8();

    let started = std::time::Instant::now();
    let read = read_tooltip(reader, &decoded).unwrap_or_else(|e| {
        eprintln!("[OCR] Failed: {}", e);
        vec![]
    });
    let snapped = snapped_lines(&read);
    let colors = read_name_colors(&read);

    if snapped.lines.is_empty() {
        println!("[OCR] No text recognized.");
    } else {
        println!(
            "\n[OCR] Recognized text ({} ms):",
            started.elapsed().as_millis()
        );
        for line in &snapped.lines {
            println!("  {}", line);
        }
    }
    if is_orb_label(&snapped.lines) {
        println!("[OCR] An orb's label ({}), not an item: showing the wiki.", snapped.lines[0]);
        return Ok(Captured::Nothing);
    }
    on_read(Capture {
        crop: cropped.to_rgba8(),
        lines: read,
        item_patch,
    });

    let (identity, ocr_lines) = snapped.identify(colors);
    println!("[Identify] {}", identity.describe());
    let item = match identity.known {
        Some(known) => local_item(known, &ocr_lines),
        None => unknown_item(identity.rarity, &ocr_lines)?,
    };
    if let Some(filled) = item.filler.as_ref().filter(|f| f.is_filled()) {
        println!(
            "[Filler] {} socket(s): {}",
            filled.sockets,
            filled.socketed_text("Socketed")
        );
    }
    match crate::price_api::site_ask(&item, identity.known, &ocr_lines) {
        crate::price_api::SiteAsk::Priced(block) => ask_price(block, crate::stata::socketed_ids(&item)),
        crate::price_api::SiteAsk::Market(block) => ask_market(block, crate::stata::socketed_ids(&item)),
        crate::price_api::SiteAsk::Currency => ask_currency(),
        crate::price_api::SiteAsk::Nothing => {}
    }
    println!(
        "[Panel] {} shown {} ms after reading started ({} stats, {} rolls)",
        item.name,
        started.elapsed().as_millis(),
        item.stats.len(),
        item.rolls.iter().flatten().count()
    );
    Ok(Captured::Item(bbox, Box::new(item)))
}
