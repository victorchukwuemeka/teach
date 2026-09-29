//! A 5x7 bitmap font, enough to label an annotation.
//!
//! This exists so the overlay can be judged by looking at it. In the real app
//! text is rendered by the web layer (KaTeX/SVG), not by blitting glyphs, so
//! this file gets deleted once the Tauri shell exists.

/// Column-major: one byte per column, bit 0 is the top row.
type Glyph = [u8; 5];

fn glyph(c: char) -> Glyph {
    match c.to_ascii_uppercase() {
        'A' => [0x7E, 0x11, 0x11, 0x11, 0x7E],
        'B' => [0x7F, 0x49, 0x49, 0x49, 0x36],
        'C' => [0x3E, 0x41, 0x41, 0x41, 0x22],
        'D' => [0x7F, 0x41, 0x41, 0x22, 0x1C],
        'E' => [0x7F, 0x49, 0x49, 0x49, 0x41],
        'F' => [0x7F, 0x09, 0x09, 0x09, 0x01],
        'G' => [0x3E, 0x41, 0x49, 0x49, 0x7A],
        'H' => [0x7F, 0x08, 0x08, 0x08, 0x7F],
        'I' => [0x00, 0x41, 0x7F, 0x41, 0x00],
        'J' => [0x20, 0x40, 0x41, 0x3F, 0x01],
        'K' => [0x7F, 0x08, 0x14, 0x22, 0x41],
        'L' => [0x7F, 0x40, 0x40, 0x40, 0x40],
        'M' => [0x7F, 0x02, 0x0C, 0x02, 0x7F],
        'N' => [0x7F, 0x04, 0x08, 0x10, 0x7F],
        'O' => [0x3E, 0x41, 0x41, 0x41, 0x3E],
        'P' => [0x7F, 0x09, 0x09, 0x09, 0x06],
        'Q' => [0x3E, 0x41, 0x51, 0x21, 0x5E],
        'R' => [0x7F, 0x09, 0x19, 0x29, 0x46],
        'S' => [0x46, 0x49, 0x49, 0x49, 0x31],
        'T' => [0x01, 0x01, 0x7F, 0x01, 0x01],
        'U' => [0x3F, 0x40, 0x40, 0x40, 0x3F],
        'V' => [0x1F, 0x20, 0x40, 0x20, 0x1F],
        'W' => [0x3F, 0x40, 0x38, 0x40, 0x3F],
        'X' => [0x63, 0x14, 0x08, 0x14, 0x63],
        'Y' => [0x07, 0x08, 0x70, 0x08, 0x07],
        'Z' => [0x61, 0x51, 0x49, 0x45, 0x43],
        '0' => [0x3E, 0x51, 0x49, 0x45, 0x3E],
        '1' => [0x00, 0x42, 0x7F, 0x40, 0x00],
        '2' => [0x42, 0x61, 0x51, 0x49, 0x46],
        '3' => [0x21, 0x41, 0x45, 0x4B, 0x31],
        '4' => [0x18, 0x14, 0x12, 0x7F, 0x10],
        '5' => [0x27, 0x45, 0x45, 0x45, 0x39],
        '6' => [0x3C, 0x4A, 0x49, 0x49, 0x30],
        '7' => [0x01, 0x71, 0x09, 0x05, 0x03],
        '8' => [0x36, 0x49, 0x49, 0x49, 0x36],
        '9' => [0x06, 0x49, 0x49, 0x29, 0x1E],
        '.' => [0x00, 0x60, 0x60, 0x00, 0x00],
        ',' => [0x00, 0x50, 0x30, 0x00, 0x00],
        ':' => [0x00, 0x36, 0x36, 0x00, 0x00],
        '-' => [0x08, 0x08, 0x08, 0x08, 0x08],
        // Dashes and the ellipsis are punctuation this program writes into its
        // own UI, so they need real glyphs. Without them the unknown-character
        // fallback quietly turned an em dash into a middot and the truncation
        // marker into a stray dot — see draw::tests.
        '\u{2014}' => [0x08, 0x08, 0x08, 0x08, 0x08], // em dash
        '\u{2013}' => [0x08, 0x08, 0x08, 0x08, 0x08], // en dash
        '\u{2026}' => [0x00, 0x40, 0x40, 0x40, 0x00], // ellipsis
        '+' => [0x08, 0x08, 0x3E, 0x08, 0x08],
        '=' => [0x14, 0x14, 0x14, 0x14, 0x14],
        '?' => [0x02, 0x01, 0x51, 0x09, 0x06],
        '\'' => [0x00, 0x05, 0x03, 0x00, 0x00],
        '(' => [0x00, 0x1C, 0x22, 0x41, 0x00],
        ')' => [0x00, 0x41, 0x22, 0x1C, 0x00],
        '>' => [0x41, 0x22, 0x14, 0x08, 0x00],
        '<' => [0x08, 0x14, 0x22, 0x41, 0x00],
        '*' => [0x14, 0x08, 0x3E, 0x08, 0x14],
        // Lowercase. Without these the whole overlay had to be uppercased, which
        // is not a cosmetic choice: a tutor's explanation rendered as ALL CAPS
        // reads as shouting, and `$x^2$` became `$X^2$` with the case change
        // silently destroying the meaning of half the maths.
        'a' => [0x20, 0x54, 0x54, 0x54, 0x78],
        'b' => [0x7F, 0x48, 0x44, 0x44, 0x38],
        'c' => [0x38, 0x44, 0x44, 0x44, 0x20],
        'd' => [0x38, 0x44, 0x44, 0x48, 0x7F],
        'e' => [0x38, 0x54, 0x54, 0x54, 0x18],
        'f' => [0x08, 0x7E, 0x09, 0x01, 0x02],
        'g' => [0x08, 0x14, 0x54, 0x54, 0x3C],
        'h' => [0x7F, 0x08, 0x04, 0x04, 0x78],
        'i' => [0x00, 0x44, 0x7D, 0x40, 0x00],
        'j' => [0x20, 0x40, 0x44, 0x3D, 0x00],
        'k' => [0x00, 0x7F, 0x10, 0x28, 0x44],
        'l' => [0x00, 0x41, 0x7F, 0x40, 0x00],
        'm' => [0x7C, 0x04, 0x18, 0x04, 0x78],
        'n' => [0x7C, 0x08, 0x04, 0x04, 0x78],
        'o' => [0x38, 0x44, 0x44, 0x44, 0x38],
        'p' => [0x7C, 0x14, 0x14, 0x14, 0x08],
        'q' => [0x08, 0x14, 0x14, 0x18, 0x7C],
        'r' => [0x7C, 0x08, 0x04, 0x04, 0x08],
        's' => [0x48, 0x54, 0x54, 0x54, 0x20],
        't' => [0x04, 0x3F, 0x44, 0x40, 0x20],
        'u' => [0x3C, 0x40, 0x40, 0x20, 0x7C],
        'v' => [0x1C, 0x20, 0x40, 0x20, 0x1C],
        'w' => [0x3C, 0x40, 0x30, 0x40, 0x3C],
        'x' => [0x44, 0x28, 0x10, 0x28, 0x44],
        'y' => [0x0C, 0x50, 0x50, 0x50, 0x3C],
        'z' => [0x44, 0x64, 0x54, 0x4C, 0x44],
        // The characters of algebra and calculus that the 5x7 cell can still
        // carry. Real typesetting needs the web layer; this is the honest
        // ceiling of a bitmap font, and it covers what a tutor actually types.
        '√' => [0x40, 0x60, 0x3A, 0x1F, 0x01],
        '²' => [0x02, 0x21, 0x39, 0x06, 0x01],
        '³' => [0x22, 0x41, 0x49, 0x36, 0x01],
        '±' => [0x44, 0x44, 0x5F, 0x44, 0x00],
        '×' => [0x22, 0x14, 0x08, 0x14, 0x22],
        '÷' => [0x08, 0x08, 0x2A, 0x08, 0x00],
        '≈' => [0x48, 0x24, 0x48, 0x24, 0x48],
        '≠' => [0x00, 0x74, 0x1C, 0x07, 0x00],
        '≤' => [0x08, 0x54, 0x62, 0x41, 0x00],
        '≥' => [0x01, 0x62, 0x54, 0x08, 0x00],
        'π' => [0x00, 0x3E, 0x02, 0x3E, 0x00],
        'θ' => [0x38, 0x7C, 0x4C, 0x7C, 0x38],
        '∫' => [0x40, 0x48, 0x77, 0x41, 0x01],
        'Σ' => [0x00, 0x63, 0x5D, 0x41, 0x00],
        '°' => [0x00, 0x06, 0x09, 0x09, 0x06],
        '→' => [0x08, 0x08, 0x2A, 0x1C, 0x08],
        '←' => [0x3E, 0x1C, 0x08, 0x08, 0x00],
        // The stand-in for anything unmapped.
        '·' => [0x00, 0x00, 0x08, 0x00, 0x00],
        _ => [0x00; 5], // space and anything unmapped
    }
}

/// Show `c` if the cell can draw it, otherwise a visible stand-in.
///
/// Space is genuinely blank on purpose; everything else that is unmapped gets a
/// middle dot, so a lossy render looks lossy rather than quietly wrong.
pub fn drawable(c: char) -> char {
    // Transliterate the typographic characters that arrive from *somewhere*,
    // not just from our own prompt. Window titles come from the X11 window and
    // the model emits dashes and ellipses whatever the prompt says, so the
    // overlay would otherwise show `· Resuming work from codebase · 1366x728`.
    let c = match c {
        '\u{2014}' | '\u{2013}' | '\u{2011}' | '\u{2212}' => '-',
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201C}' | '\u{201D}' => '"',
        '\u{00A0}' => ' ',
        other => other,
    };
    if c.is_whitespace() || glyph(c) != [0x00; 5] {
        c
    } else {
        // Genuinely unmappable, e.g. CJK. A middle dot says "there was a
        // character here and we have no glyph", which is honest and keeps the
        // rest of the line's alignment readable.
        '\u{00B7}'
    }
}

pub const GLYPH_W: usize = 5;
pub const GLYPH_H: usize = 7;
/// one blank column between characters
pub const ADVANCE: usize = GLYPH_W + 1;

pub fn text_width(text: &str, scale: usize) -> usize {
    text.chars().count() * ADVANCE * scale
}

/// Draw `text` onto a frame, top-left at (x, y). Returns the width drawn.
pub fn draw_text(
    frame: &mut teach_capture::Frame,
    x: usize,
    y: usize,
    text: &str,
    scale: usize,
    color: [u8; 4],
) -> usize {
    let mut pen = x;
    for ch in text.chars() {
        let g = glyph(drawable(ch));
        for (col, bits) in g.iter().enumerate() {
            for row in 0..GLYPH_H {
                if bits & (1 << row) == 0 {
                    continue;
                }
                for sy in 0..scale {
                    for sx in 0..scale {
                        frame.blend(pen + col * scale + sx, y + row * scale + sy, color, 1.0);
                    }
                }
            }
        }
        pen += ADVANCE * scale;
    }
    pen - x
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawn(c: char) -> usize {
        glyph(c).iter().map(|b| b.count_ones() as usize).sum()
    }

    #[test]
    fn every_lowercase_letter_is_actually_drawn() {
        // A glyph table entry that is all zeros renders as a gap that looks like
        // a space, which is exactly the bug this table is here to prevent.
        for c in 'a'..='z' {
            assert!(
                drawn(c) >= 6,
                "lowercase {c:?} is nearly blank ({} pixels)",
                drawn(c)
            );
            assert!(
                glyph(c.to_ascii_uppercase()) != [0x00; 5],
                "uppercase {c:?} missing"
            );
        }
    }

    #[test]
    fn the_maths_characters_are_actually_drawn() {
        // Three is the floor, and `÷` and `°` sit exactly on it: a divide sign
        // and a degree sign really are only three marks. The point of the test
        // is to catch an entry that is all zeros or one stray pixel.
        for c in [
            '√', '²', '³', '±', '×', '÷', '≈', '≠', '≤', '≥', 'π', 'θ', '∫', 'Σ', '°', '→', '←',
        ] {
            assert!(drawn(c) >= 3, "{c:?} is nearly blank ({} pixels)", drawn(c));
        }
    }

    #[test]
    fn unmapped_characters_become_a_visible_dot() {
        // Not dropped. `x²` used to render as `x` with nothing where the
        // superscript was, so a broken formula looked like a correct one.
        assert_eq!(drawable('x'), 'x');
        assert_eq!(drawable('²'), '²');
        assert_eq!(drawable('中'), '·');
        assert_eq!(drawable(' '), ' ');
    }

    /// The window title in the live log was `Resuming work from codebase —
    /// 1366x728`. That em-dash comes from X11, so no prompt can prevent it.
    #[test]
    fn transliterates_typography_from_sources_we_do_not_control() {
        assert_eq!(drawable('\u{2014}'), '-', "em dash");
        assert_eq!(drawable('\u{2013}'), '-', "en dash");
        assert_eq!(drawable('\u{2011}'), '-', "non-breaking hyphen");
        assert_eq!(drawable('\u{2019}'), '\'', "right single quote");
        assert_eq!(drawable('\u{00A0}'), ' ', "nbsp");
    }
}
