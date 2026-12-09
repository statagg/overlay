use std::ops::RangeInclusive;

pub struct Masked<'a> {
    pub width: i32,
    pub height: i32,
    pub pixels: &'a [(usize, [f32; 3])],
    pub norm: f32,
}

pub struct Channels<'a> {
    pub width: i32,
    pub height: i32,
    pub rgb: &'a [f32],
}

pub fn score(template: &Masked, image: &Channels, x: i32, y: i32) -> f32 {
    let (mut sum, mut squares, mut dot) = (0.0f32, 0.0f32, 0.0f32);
    for &(i, c) in template.pixels {
        let (tx, ty) = ((i as i32) % template.width, (i as i32) / template.width);
        let at = (((y + ty) * image.width + x + tx) * 3) as usize;
        let p = &image.rgb[at..at + 3];
        sum += p[0] + p[1] + p[2];
        squares += p[0] * p[0] + p[1] * p[1] + p[2] * p[2];
        dot += p[0] * c[0] + p[1] * c[1] + p[2] * c[2];
    }
    let n = (template.pixels.len() * 3) as f32;
    let variance = squares - sum * sum / n;
    if variance <= 1e-3 || template.norm <= 1e-3 {
        return 0.0;
    }
    dot / (variance.sqrt() * template.norm)
}

pub fn best(
    template: &Masked,
    image: &Channels,
    xs: RangeInclusive<i32>,
    ys: RangeInclusive<i32>,
) -> Option<(f32, i32, i32)> {
    let xs = *xs.start().max(&0)..=*xs.end().min(&(image.width - template.width));
    let ys = *ys.start().max(&0)..=*ys.end().min(&(image.height - template.height));
    let mut best: Option<(f32, i32, i32)> = None;
    for y in ys {
        for x in xs.clone() {
            let score = score(template, image, x, y);
            if best.is_none_or(|(b, _, _)| score > b) {
                best = Some((score, x, y));
            }
        }
    }
    best
}

pub fn half_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exponent = ((bits >> 10) & 0x1f) as u32;
    let mantissa = (bits & 0x3ff) as u32;
    match exponent {
        0 => {
            let value = mantissa as f32 / (1u32 << 24) as f32;
            if sign != 0 { -value } else { value }
        }
        31 => f32::from_bits(sign | 0x7f80_0000 | (mantissa << 13)),
        _ => f32::from_bits(sign | ((exponent + 112) << 23) | (mantissa << 13)),
    }
}

pub fn srgb_encode(linear: f32) -> f32 {
    if linear <= 0.003_130_8 {
        12.92 * linear
    } else {
        1.055 * linear.powf(1.0 / 2.4) - 0.055
    }
}

pub struct ToneTable(Box<[u8; 65536]>);

impl ToneTable {
    pub fn new(white: f32) -> Self {
        let values: Vec<u8> = (0..=u16::MAX)
            .map(|bits| {
                let linear = half_to_f32(bits) / white;
                let linear = if linear.is_nan() { 0.0 } else { linear.clamp(0.0, 1.0) };
                (srgb_encode(linear) * 255.0 + 0.5) as u8
            })
            .collect();
        ToneTable(values.into_boxed_slice().try_into().expect("65,536 entries"))
    }

    pub fn map(&self, src: &[u8], width: usize, height: usize, pitch: usize, out: &mut [u8]) {
        let table = &*self.0;
        for y in 0..height {
            let row = src[y * pitch..y * pitch + width * 8].as_chunks::<8>().0;
            let dst = out[y * width * 4..(y + 1) * width * 4].as_chunks_mut::<4>().0;
            for (s, d) in row.iter().zip(dst) {
                d[0] = table[u16::from_le_bytes([s[0], s[1]]) as usize];
                d[1] = table[u16::from_le_bytes([s[2], s[3]]) as usize];
                d[2] = table[u16::from_le_bytes([s[4], s[5]]) as usize];
                d[3] = 255;
            }
        }
    }
}

pub struct ReaderTable {
    encoded: Box<[f32; 65536]>,
    linear: Box<[f32; 65536]>,
    gain: Box<[f32; 65536]>,
    gold_gain: Box<[f32; 65536]>,
}

impl ReaderTable {
    const ART: f32 = 0.25;
    const RAMP: f32 = 1.5;
    const GOLD: [f32; 3] = [0.570, 0.450, 0.184];
    const GOLD_HUE: f32 = 0.1;
    const GOLD_FLOOR: f32 = 0.02;

    pub fn brightness(m: f32) -> f32 {
        if m <= Self::ART {
            Self::ART * srgb_encode(m / Self::ART)
        } else {
            Self::ART + (1.0 - Self::ART) * ((m - Self::ART) / (1.0 - Self::ART)).powf(Self::RAMP)
        }
    }

    pub fn new(white: f32) -> Self {
        let mut encoded = vec![0f32; 65536];
        let mut linear = vec![0f32; 65536];
        let mut gain = vec![0f32; 65536];
        let mut gold_gain = vec![0f32; 65536];
        let gain_at = |m: f32| {
            let e = srgb_encode(m);
            if m >= 1.0 {
                1.0
            } else if e > 0.0 {
                Self::brightness(m) / e
            } else {
                0.0
            }
        };
        for bits in 0..=u16::MAX {
            let value = half_to_f32(bits) / white;
            let value = if value.is_nan() { 0.0 } else { value.max(0.0) };
            let m = value.min(1.0);
            encoded[bits as usize] = srgb_encode(m);
            linear[bits as usize] = value;
            gain[bits as usize] = gain_at(m);
            gold_gain[bits as usize] = gain_at((value / Self::GOLD[0]).min(1.0));
        }
        let table = |v: Vec<f32>| v.into_boxed_slice().try_into().expect("65,536 entries");
        ReaderTable {
            encoded: table(encoded),
            linear: table(linear),
            gain: table(gain),
            gold_gain: table(gold_gain),
        }
    }

    fn is_gold([r, g, b]: [f32; 3]) -> bool {
        if r <= Self::GOLD_FLOOR {
            return false;
        }
        let green = g / r - Self::GOLD[1] / Self::GOLD[0];
        let blue = b / r - Self::GOLD[2] / Self::GOLD[0];
        green * green + blue * blue < Self::GOLD_HUE * Self::GOLD_HUE
    }

    pub fn pixel(&self, bits: [u16; 3]) -> [u8; 3] {
        let e = bits.map(|b| self.encoded[b as usize]);
        let gain = if Self::is_gold(bits.map(|b| self.linear[b as usize])) {
            self.gold_gain[bits[0] as usize]
        } else {
            let top = if e[0] >= e[1] && e[0] >= e[2] {
                bits[0]
            } else if e[1] >= e[2] {
                bits[1]
            } else {
                bits[2]
            };
            self.gain[top as usize]
        };
        e.map(|e| (e * 255.0 * gain + 0.5) as u8)
    }

    pub fn map(&self, src: &[u8], width: usize, height: usize, pitch: usize, out: &mut [u8]) {
        for y in 0..height {
            let row = src[y * pitch..y * pitch + width * 8].as_chunks::<8>().0;
            let dst = out[y * width * 4..(y + 1) * width * 4].as_chunks_mut::<4>().0;
            for (s, d) in row.iter().zip(dst) {
                let [r, g, b] = self.pixel([
                    u16::from_le_bytes([s[0], s[1]]),
                    u16::from_le_bytes([s[2], s[3]]),
                    u16::from_le_bytes([s[4], s[5]]),
                ]);
                *d = [r, g, b, 255];
            }
        }
    }
}

pub fn paper_white(src: &[u8], pitch: usize, (x, y, w, h): (usize, usize, usize, usize)) -> Option<f32> {
    const NEUTRAL: f32 = 0.06;
    const FLOOR: f32 = 0.02;
    const MIN_PIXELS: u32 = 40;
    let mut counts = vec![0u32; 1 << 15];
    for row in y..y + h {
        let row = src[row * pitch + x * 8..row * pitch + (x + w) * 8].as_chunks::<8>().0;
        for s in row {
            let bits = [
                u16::from_le_bytes([s[0], s[1]]),
                u16::from_le_bytes([s[2], s[3]]),
                u16::from_le_bytes([s[4], s[5]]),
            ];
            let top = bits[0].max(bits[1]).max(bits[2]);
            if bits.iter().any(|&b| b >= 0x7c00) {
                continue;
            }
            let max = half_to_f32(top);
            let min = half_to_f32(bits[0].min(bits[1]).min(bits[2]));
            if max > FLOOR && max - min <= NEUTRAL * max {
                counts[top as usize] += 1;
            }
        }
    }
    let most = *counts.iter().max()?;
    let (bits, _) = (counts.iter().enumerate())
        .rfind(|&(_, &n)| n >= MIN_PIXELS && n >= most / 4)?;
    Some(half_to_f32(bits as u16))
}
