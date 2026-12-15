//! The accent colour as CSS custom properties, with text shades that keep 4.5:1 contrast.

/// gloss's violet.
pub(crate) const DEFAULT_ACCENT: &str = "#7457f2";

/// The page backgrounds of the light and dark themes, as `site.css` sets them.
const LIGHT_BG: [u8; 3] = [0xff, 0xff, 0xff];
const DARK_BG: [u8; 3] = [0x10, 0x11, 0x14];

/// The contrast text needs: 4.5:1, with a little room for rounding.
const READABLE: f64 = 4.6;

/// On the dark theme, accent text is lighter than it needs to be, which reads better there.
const READABLE_DARK: f64 = 6.0;

/// The `:root` rules for an accent colour. A hex colour also sets `--gloss-accent-text` for
/// each theme, darkened or lightened until it reads on the page; other CSS colours are used as
/// they are.
pub(crate) fn accent_css(accent: &str) -> String {
    let accent = accent.trim();
    let Some(rgb) = parse_hex(accent) else {
        let safe = !accent.is_empty()
            && accent.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '(' | ')' | ',' | '.' | '%' | ' ' | '-'));
        let accent = if safe { accent } else { DEFAULT_ACCENT };
        return format!(":root{{--gloss-accent:{accent};--gloss-accent-text:{accent}}}");
    };
    let light = readable(rgb, LIGHT_BG, [0, 0, 0], READABLE);
    let dark = readable(rgb, DARK_BG, [0xff, 0xff, 0xff], READABLE_DARK);
    let on = if contrast(rgb, [0xff, 0xff, 0xff]) >= contrast(rgb, [0x11, 0x11, 0x11]) { "#fff" } else { "#111" };
    format!(
        ":root{{--gloss-accent:{};--gloss-accent-text:{};--gloss-on-accent:{on}}}\
         :root[data-theme=\"dark\"]{{--gloss-accent-text:{}}}\
         @media (prefers-color-scheme:dark){{:root:not([data-theme]){{--gloss-accent-text:{}}}}}",
        hex(rgb),
        hex(light),
        hex(dark),
        hex(dark)
    )
}

/// `#rgb` or `#rrggbb`.
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    let value = |hex: &str| u8::from_str_radix(hex, 16).ok();
    match digits.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, c) in digits.chars().enumerate() {
                out[i] = value(&c.to_string())? * 17;
            }
            Some(out)
        }
        6 => Some([value(&digits[0..2])?, value(&digits[2..4])?, value(&digits[4..6])?]),
        _ => None,
    }
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2])
}

/// `color`, mixed toward `toward` in steps until its contrast on `bg` is at least `target`.
fn readable(color: [u8; 3], bg: [u8; 3], toward: [u8; 3], target: f64) -> [u8; 3] {
    for step in 0..=20 {
        let t = f64::from(step) / 20.0;
        let mixed = [0, 1, 2].map(|i| (f64::from(color[i]) * (1.0 - t) + f64::from(toward[i]) * t).round() as u8);
        if contrast(mixed, bg) >= target {
            return mixed;
        }
    }
    toward
}

/// The WCAG contrast ratio of two colours.
fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let channel = |value: u8| {
        let c = f64::from(value) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * channel(rgb[0]) + 0.7152 * channel(rgb[1]) + 0.0722 * channel(rgb[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accents_get_readable_text_shades() {
        for accent in ["#7457f2", "#ffd400", "#0f766e", "#888", "#000000", "#ffffff"] {
            let rgb = parse_hex(accent).unwrap();
            assert!(contrast(readable(rgb, LIGHT_BG, [0, 0, 0], READABLE), LIGHT_BG) >= 4.5, "{accent} on light");
            assert!(contrast(readable(rgb, DARK_BG, [0xff, 0xff, 0xff], READABLE_DARK), DARK_BG) >= 4.5, "{accent} on dark");
        }
        assert_eq!(parse_hex("#abc"), Some([0xaa, 0xbb, 0xcc]));
        assert!(accent_css("#7457f2").starts_with(":root{--gloss-accent:#7457f2;--gloss-accent-text:#7457f2;"));
        assert_eq!(accent_css("rebeccapurple"), ":root{--gloss-accent:rebeccapurple;--gloss-accent-text:rebeccapurple}");
        assert!(accent_css("red}</style>").contains(DEFAULT_ACCENT));
    }
}
