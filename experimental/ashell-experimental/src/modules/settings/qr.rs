//! A QR code as an SVG: dark modules on a light ground inside a quiet zone,
//! whatever the theme, as phones scan them.

use std::fmt::Write;

use qrcode::{Color, QrCode};

/// The light modules round the code a scanner needs, as the standard asks.
const QUIET: usize = 4;

/// `text` as a QR code, one unit a module; `None` when it does not fit in one.
pub fn svg(text: &str) -> Option<String> {
    let code = QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let side = width + 2 * QUIET;

    let mut dark = String::new();
    for (index, color) in code.to_colors().into_iter().enumerate() {
        if color == Color::Dark {
            let (x, y) = (index % width + QUIET, index / width + QUIET);
            let _ = write!(dark, "M{x} {y}h1v1h-1z");
        }
    }

    Some(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {side} {side}" shape-rendering="crispEdges"><rect width="{side}" height="{side}" fill="#fff"/><path d="{dark}" fill="#000"/></svg>"##
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_has_its_quiet_zone_round_it() {
        let svg = svg("WIFI:T:nopass;S:Café;;").unwrap();
        let width = QrCode::new("WIFI:T:nopass;S:Café;;").unwrap().width();
        let side = width + 2 * QUIET;

        assert!(svg.contains(&format!(r#"viewBox="0 0 {side} {side}""#)));
        assert!(!svg.contains("M0 0"));
        assert!(svg.contains(&format!("M{QUIET} {QUIET}h1v1h-1z")));
    }
}
