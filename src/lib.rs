pub mod affixes;
pub mod amounts;
pub mod app;
pub mod capture;
pub mod capture_record;
pub mod captures;
pub mod catalog;
pub mod currency_list;
pub mod filler;
pub mod hotkeys;
pub use reader::lexicon;
pub mod market_api;
pub mod looks;
pub mod ocr;
pub mod panel;
pub mod pipeline;
pub mod price_api;
pub mod price_bar;
pub mod px_rect;
pub mod realm;
pub mod rune_list;
pub mod site;
pub mod stat_text;
pub mod stata;
pub mod wiki;

pub fn read_capped(path: &std::path::Path, max: u64) -> std::io::Result<Vec<u8>> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    if len > max {
        let why = format!("{len} bytes, over the {max} it may be");
        return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, why));
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(max).read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub fn read_capped_text(path: &std::path::Path, max: u64) -> std::io::Result<String> {
    String::from_utf8(read_capped(path, max)?).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))
}

pub fn read_small(path: &std::path::Path, max: u64) -> Option<Vec<u8>> {
    match read_capped(path, max) {
        Ok(bytes) => Some(bytes),
        Err(e) => {
            if e.kind() == std::io::ErrorKind::FileTooLarge {
                println!("[Files] {} not read: {e}", path.display());
            }
            None
        }
    }
}
