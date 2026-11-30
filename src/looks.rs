use image::{DynamicImage, RgbaImage, imageops::FilterType};
use stata_client::{Art, BaseLooks, Looks};

const HD_CELL: f32 = 98.0 / 2160.0;
const CLASSIC_CELL: f32 = 28.0 / 600.0;

const PATCH_RADIUS_CELLS: f32 = 3.3;

const COARSE_CELL: f32 = 24.0;

const MIN_FIT: f32 = 0.8;
const FULL_LEAD: f32 = 0.2;
pub const MIN_SCORE: f32 = 0.35;

#[derive(Clone)]
pub struct ItemPatch {
    pub image: RgbaImage,
    pub cursor: (u32, u32),
    pub screen_height: u32,
}

pub fn cut_patch(screen: &DynamicImage, cursor: (i32, i32)) -> Option<ItemPatch> {
    let (width, height) = (screen.width() as i32, screen.height() as i32);
    let (cx, cy) = cursor;
    if !(0..width).contains(&cx) || !(0..height).contains(&cy) {
        return None;
    }
    let cell = height as f32 * HD_CELL.max(CLASSIC_CELL);
    let radius = (cell * PATCH_RADIUS_CELLS).ceil() as i32;
    let (x0, y0) = ((cx - radius).max(0), (cy - radius).max(0));
    let (x1, y1) = ((cx + radius).min(width), (cy + radius).min(height));
    Some(ItemPatch {
        image: screen
            .crop_imm(x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32)
            .to_rgba8(),
        cursor: ((cx - x0) as u32, (cy - y0) as u32),
        screen_height: height as u32,
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct LookMatch {
    pub look: Option<u32>,
    pub score: f32,
    pub fits: Vec<f32>,
    pub graphics: &'static str,
}

pub fn match_look(patch: &ItemPatch, base: &BaseLooks) -> Option<LookMatch> {
    let tried = [
        ("hd", &base.hd, HD_CELL),
        ("classic", &base.classic, CLASSIC_CELL),
    ];
    let (graphics, fits) = (tried.iter())
        .filter(|(_, arts, _)| !arts.is_empty())
        .map(|&(graphics, arts, ratio)| {
            let cell = patch.screen_height as f32 * ratio;
            let fits: Vec<f32> = (arts.iter())
                .map(|art| best_fit(patch, art, base.w, base.h, cell))
                .collect();
            (graphics, fits)
        })
        .max_by(|a, b| top(&a.1).0.total_cmp(&top(&b.1).0))?;
    let (best, second) = top(&fits);
    let score = if best >= MIN_FIT {
        ((best - second) / FULL_LEAD).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let look = (fits.iter().position(|&f| f == best))
        .filter(|_| score >= MIN_SCORE)
        .map(|i| i as u32 + 1);
    Some(LookMatch {
        look,
        score,
        fits,
        graphics,
    })
}

fn top(fits: &[f32]) -> (f32, f32) {
    fits.iter().fold(
        (-1.0, -1.0),
        |(a, b), &f| {
            if f > a { (f, a) } else { (a, b.max(f)) }
        },
    )
}

pub struct Template {
    width: i32,
    height: i32,
    pixels: Vec<(usize, [f32; 3])>,
    norm: f32,
}

impl Template {
    fn new(art: &Art, width: u32, height: u32) -> Option<Template> {
        let image = RgbaImage::from_raw(art.width, art.height, art.rgba.clone())?;
        let scaled = DynamicImage::ImageRgba8(image)
            .resize_exact(width, height, FilterType::Triangle)
            .to_rgba8();
        Template::of_image(&scaled)
    }

    pub fn of_image(scaled: &RgbaImage) -> Option<Template> {
        let (width, height) = scaled.dimensions();
        let masked: Vec<(usize, [f32; 3])> = (scaled.pixels().enumerate())
            .filter(|(_, p)| p[3] >= 128)
            .map(|(i, p)| (i, [p[0] as f32, p[1] as f32, p[2] as f32]))
            .collect();
        if masked.is_empty() {
            return None;
        }
        let n = (masked.len() * 3) as f32;
        let mean = masked.iter().map(|(_, c)| c[0] + c[1] + c[2]).sum::<f32>() / n;
        let pixels: Vec<(usize, [f32; 3])> = (masked.into_iter())
            .map(|(i, c)| (i, [c[0] - mean, c[1] - mean, c[2] - mean]))
            .collect();
        let norm = (pixels.iter())
            .map(|(_, c)| c[0] * c[0] + c[1] * c[1] + c[2] * c[2])
            .sum::<f32>()
            .sqrt();
        Some(Template {
            width: width as i32,
            height: height as i32,
            pixels,
            norm,
        })
    }

    fn masked(&self) -> pixel_match::Masked<'_> {
        pixel_match::Masked {
            width: self.width,
            height: self.height,
            pixels: &self.pixels,
            norm: self.norm,
        }
    }
}

pub struct Scaled {
    width: i32,
    height: i32,
    rgb: Vec<f32>,
    cursor: (i32, i32),
}

impl Scaled {
    fn new(patch: &ItemPatch, factor: f32) -> Scaled {
        let width = ((patch.image.width() as f32 * factor).round() as u32).max(1);
        let height = ((patch.image.height() as f32 * factor).round() as u32).max(1);
        let scaled = DynamicImage::ImageRgba8(patch.image.clone())
            .resize_exact(width, height, FilterType::Triangle)
            .to_rgb8();
        Scaled {
            width: width as i32,
            height: height as i32,
            rgb: scaled.as_raw().iter().map(|&v| v as f32).collect(),
            cursor: (
                (patch.cursor.0 as f32 * factor) as i32,
                (patch.cursor.1 as f32 * factor) as i32,
            ),
        }
    }

    pub fn best(
        &self,
        template: &Template,
        xs: std::ops::RangeInclusive<i32>,
        ys: std::ops::RangeInclusive<i32>,
    ) -> Option<(f32, i32, i32)> {
        let image = pixel_match::Channels {
            width: self.width,
            height: self.height,
            rgb: &self.rgb,
        };
        pixel_match::best(&template.masked(), &image, xs, ys)
    }
}

fn best_fit(patch: &ItemPatch, art: &Art, w: u32, h: u32, cell: f32) -> f32 {
    if !(1..=Looks::MAX_CELLS).contains(&w) || !(1..=Looks::MAX_CELLS).contains(&h) {
        return -1.0;
    }
    let pass = |cell_px: f32| {
        let factor = (cell_px / cell).min(1.0);
        let size = |cells: u32| ((cells as f32 * cell * factor).round() as u32).max(1);
        let template = Template::new(art, size(w), size(h))?;
        Some((Scaled::new(patch, factor), template, factor))
    };
    let Some((coarse, template, coarse_factor)) = pass(COARSE_CELL) else {
        return -1.0;
    };
    let (cx, cy) = coarse.cursor;
    let Some((coarse_score, x, y)) = coarse.best(
        &template,
        cx - template.width + 1..=cx,
        cy - template.height + 1..=cy,
    ) else {
        return -1.0;
    };
    let Some((fine, template, fine_factor)) = pass(cell) else {
        return coarse_score;
    };
    let ratio = fine_factor / coarse_factor;
    let reach = ratio.ceil() as i32 + 1;
    let (fx, fy) = (
        (x as f32 * ratio).round() as i32,
        (y as f32 * ratio).round() as i32,
    );
    (fine.best(&template, fx - reach..=fx + reach, fy - reach..=fy + reach))
        .map_or(coarse_score, |(score, _, _)| score)
}

pub fn base_code(parse: &serde_json::Value) -> Option<&str> {
    parse["base"].as_str()?.strip_prefix("base:")
}

pub fn looks_for<'a>(
    parse: &'a serde_json::Value,
    looks: &'a Looks,
) -> Option<(&'a str, &'a BaseLooks)> {
    let item = parse["item"].as_str().and_then(|id| looks.items.get_key_value(id));
    if let Some((id, own)) = item {
        return Some((id, own));
    }
    let code = base_code(parse)?;
    Some((code, looks.bases.get(code)?))
}
