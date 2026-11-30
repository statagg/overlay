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
