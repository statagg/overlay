pub(crate) const ABOUT_ONE: f64 = 0.95;

#[derive(Clone, Debug, PartialEq)]
pub enum Piece {
    Text(String),
    Unit(String),
}

pub fn unit_label(name: &str) -> String {
    match name.strip_prefix("Perfect ") {
        Some(gem) => format!("P.{}", gem),
        None => name.to_string(),
    }
}

pub(crate) fn amount(x: f64) -> String {
    if x >= 10.0 {
        format!("{:.0}", x)
    } else if x >= ABOUT_ONE {
        let tenth = (x * 10.0).round() / 10.0;
        if (tenth - tenth.round()).abs() < 0.05 {
            format!("{:.0}", tenth)
        } else {
            format!("{:.1}", tenth)
        }
    } else {
        significant(x)
    }
}

pub(crate) fn significant(x: f64) -> String {
    if x <= 0.0 {
        return "0".to_string();
    }
    let decimals = (1 - x.log10().floor() as i32).max(0) as usize;
    let text = format!("{:.*}", decimals, x);
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        text
    }
}
