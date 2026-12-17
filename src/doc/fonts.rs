//! The characters of a `.doc` that are in a symbol font.
//!
//! Wingdings, Wingdings 2 and Webdings draw their own pictures for the codes
//! of ordinary characters, so the text alone does not say what Word shows. A
//! file has them in three ways:
//!
//! - placed with "Insert Symbol": a U+0028 whose run names the font and the
//!   code (`sprmCSymbol`, [MS-DOC] §2.6.1);
//! - typed as a private-use character, `U+F000` plus the font's code;
//! - typed as the plain code, U+0021 to U+00FF, in a run set in the font.
//!
//! [`SymbolRuns`] says which character is one, and the decoder gives each the
//! same way: `U+F000` plus the code, with the name of its font beside it
//! ([`TextSpan::font_name`](crate::ir::TextSpan::font_name) in the IR). What
//! the font draws for the code is left to the caller. A symbol is one UTF-16
//! unit in the file and in the text given, so the character positions of what
//! follows it hold.
//!
//! The font of a character is an index into the font table (`SttbfFfn`,
//! §2.9.286): `sprmCRgFtc0` gives it for U+0020..U+007F and `sprmCRgFtc2` for
//! the characters outside it.

use std::sync::Arc;

use super::sprm::ChpProps;
use super::styles::{StyleDef, style_ftc_other};
use crate::core::symbol_font::{SymbolFont, symbol_font};

/// `cData` MUST NOT exceed this ([MS-DOC] §2.9.286).
const MAX_FONTS: usize = 0x7FF0;
/// The fixed part of an `FFN`: `ffid` (1), `wWeight` (2), `chs` (1),
/// `ixchSzAlt` (1), `panose` (10) and `fs` (24); the UTF-16 name follows.
const FFN_FIXED_LEN: usize = 39;

/// The name of each font of the `SttbfFfn` at `fc`/`lcb` in the table stream,
/// in order. Bounded by the structure and the stream: a damaged table gives a
/// short list, never an error.
pub(crate) fn parse_font_names(table: &[u8], fc: u32, lcb: u32) -> Vec<Arc<str>> {
    let mut names = Vec::new();
    for_each_font(table, fc, lcb, |ffn| names.push(Arc::from(ffn_name(ffn))));
    names
}

/// Whether text set in the font `name` is read as symbols: the fonts forms
/// draw their boxes and ticks with. Not Symbol, whose text is Greek letters
/// and mathematical signs, nor Wingdings 3, whose glyphs are arrows.
pub(crate) fn is_symbol_font(name: &str) -> bool {
    matches!(
        symbol_font(name),
        Some(SymbolFont::Wingdings | SymbolFont::Wingdings2 | SymbolFont::Webdings)
    )
}

/// The name of the font an `FFN` describes.
fn ffn_name(ffn: &[u8]) -> String {
    char::decode_utf16(
        ffn.get(FFN_FIXED_LEN..)
            .unwrap_or_default()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .take_while(|&u| u != 0)
            .take(64),
    )
    .map(|r| r.unwrap_or('\u{FFFD}'))
    .collect()
}

/// Call `f` with each `FFN` of the `SttbfFfn` at `fc`/`lcb` in the table
/// stream, in order. Bounded by the structure and the stream: a damaged
/// table gives fewer fonts, never an error.
fn for_each_font(table: &[u8], fc: u32, lcb: u32, mut f: impl FnMut(&[u8])) {
    let start = fc as usize;
    if lcb < 4 || start >= table.len() {
        return;
    }
    let end = start.saturating_add(lcb as usize).min(table.len());
    let sttb = &table[start..end];
    // The size is clamped to the stream, so fewer than the four header bytes
    // can remain.
    let [c0, c1, e0, e1, ..] = *sttb else {
        return;
    };
    let c_data = usize::from(u16::from_le_bytes([c0, c1])).min(MAX_FONTS);
    let cb_extra = usize::from(u16::from_le_bytes([e0, e1]));
    let mut pos = 4usize;
    for _ in 0..c_data {
        let Some(&cch) = sttb.get(pos) else { break };
        let cch = usize::from(cch);
        let Some(ffn) = sttb.get(pos + 1..pos + 1 + cch) else {
            break;
        };
        f(ffn);
        pos += 1 + cch + cb_extra;
    }
}

/// The language a damaged header leaves open, taken from what the font table
/// declares: each `FFN` states the character set (`chs`, [MS-DOC] §2.9.102)
/// its font was chosen for, and the 8-bit text of a Cyrillic, Greek, Hebrew,
/// Arabic, Baltic, Central European, Turkish, Vietnamese, Thai or East Asian
/// document is in the code page of those fonts. The character set most of the
/// fonts that state a non-Western one name decides, the first named winning a
/// tie; `None` when no font states one. Returns that character set and a
/// language ID with its code page.
pub(crate) fn language_from_font_charsets(table: &[u8], fc: u32, lcb: u32) -> Option<(u8, u16)> {
    let mut counts: Vec<(u8, usize)> = Vec::new();
    for_each_font(table, fc, lcb, |ffn| {
        let Some(&chs) = ffn.get(3) else { return };
        if super::codepage::lid_for_charset(chs).is_none() {
            return;
        }
        match counts.iter_mut().find(|(c, _)| *c == chs) {
            Some((_, n)) => *n += 1,
            None => counts.push((chs, 1)),
        }
    });
    let best = counts.iter().map(|&(_, n)| n).max()?;
    let (chs, _) = *counts.iter().find(|&&(_, n)| n == best)?;
    Some((chs, super::codepage::lid_for_charset(chs)?))
}

/// Which characters of the text are in a symbol font, by character position.
#[derive(Debug, Clone, Default)]
pub(crate) struct SymbolRuns {
    /// The font table's names.
    names: Vec<Arc<str>>,
    /// Runs that state the font of the characters outside U+0020..U+007F
    /// (directly or through a character style): `(start, end, font)`, sorted
    /// by `start`. `None` is a run in a font that is no symbol font, which
    /// must not fall through to its paragraph's.
    other: Vec<(u32, u32, Option<u16>)>,
    /// Paragraphs whose style gives those characters a symbol font, sorted by
    /// `start`.
    paragraphs: Vec<(u32, u32, u16)>,
    /// Runs whose own `sprmCRgFtc0` is a symbol font, sorted by `start`.
    ascii: Vec<(u32, u32, u16)>,
    /// Runs with a `sprmCSymbol`, `(start, end, font, code)`, sorted by
    /// `start`.
    placed: Vec<(u32, u32, u16, u16)>,
    /// For a private-use character in no symbol font, the font it is in
    /// ([`Self::name_private_use`]): runs that state the font of the
    /// characters outside U+0020..U+007F, paragraphs whose style does, and
    /// the document's default. Empty, and `None`, when the text has no such
    /// character.
    plain_runs: Vec<(u32, u32, u16)>,
    plain_paragraphs: Vec<(u32, u32, u16)>,
    plain_default: Option<u16>,
}

impl SymbolRuns {
    /// No character is in a symbol font.
    pub(crate) fn none() -> Self {
        Self::default()
    }

    /// The symbols among `cp_runs` (every character run of the document with
    /// its properties, as character positions), given the names of the
    /// document's fonts ([`parse_font_names`]).
    ///
    /// The font of a character outside U+0020..U+007F is its run's own
    /// `sprmCRgFtc2`, else the one its character style gives; a run with
    /// neither is in its paragraph's style font, from `paragraphs` (`(start,
    /// end, istd)`), so a symbol-font paragraph style reaches the runs that
    /// carry no font of their own ([MS-DOC] §2.4.6.1 applies the paragraph
    /// style, then the character style, then the run). For U+0020..U+007F only
    /// the run's own `sprmCRgFtc0` is read, not a style's.
    pub(crate) fn from_runs(
        cp_runs: &[(u32, u32, ChpProps)],
        names: Vec<Arc<str>>,
        styles: &[StyleDef],
        paragraphs: &[(u32, u32, u16)],
    ) -> Self {
        let symbol: Vec<bool> = names.iter().map(|n| is_symbol_font(n)).collect();
        let is_symbol = |index: u16| symbol.get(usize::from(index)).copied().unwrap_or(false);
        let runs = || cp_runs.iter().filter(|(start, end, _)| end > start);
        let mut other = Vec::new();
        let mut ascii = Vec::new();
        let mut in_paragraphs = Vec::new();
        if symbol.contains(&true) {
            other = runs()
                .filter_map(|(start, end, props)| {
                    let index = props
                        .ftc_other
                        .or_else(|| style_ftc_other(styles, props.istd_char?))?;
                    Some((*start, *end, Some(index).filter(|&i| is_symbol(i))))
                })
                .collect();
            ascii = runs()
                .filter_map(|(start, end, props)| {
                    Some((*start, *end, props.ftc_ascii.filter(|&i| is_symbol(i))?))
                })
                .collect();
            in_paragraphs = paragraphs
                .iter()
                .filter(|(start, end, _)| end > start)
                .filter_map(|&(start, end, istd)| {
                    let index = style_ftc_other(styles, istd)?;
                    is_symbol(index).then_some((start, end, index))
                })
                .collect();
        }
        let mut placed: Vec<_> = runs()
            .filter_map(|(start, end, props)| {
                let (font, code) = props.rare.as_ref()?.symbol?;
                Some((*start, *end, font, code))
            })
            .collect();
        other.sort_by_key(|&(start, ..)| start);
        ascii.sort_by_key(|&(start, ..)| start);
        in_paragraphs.sort_by_key(|&(start, ..)| start);
        placed.sort_by_key(|&(start, ..)| start);
        if in_paragraphs.is_empty() && other.iter().all(|r| r.2.is_none()) {
            other.clear();
        }
        Self {
            names,
            other,
            paragraphs: in_paragraphs,
            ascii,
            placed,
            ..Self::default()
        }
    }

    /// Also give the name of the font of each private-use character
    /// (U+F021..U+F0FF) in no symbol font: Word draws the font's own glyph
    /// for the code, or its missing-glyph box, so the caller needs the font
    /// to tell what is shown. The font is its run's (`sprmCRgFtc2`, or its
    /// character style's), else its paragraph style's (`paragraphs`, `(start,
    /// end, istd)`), else the document's default for such text
    /// (`rgftcStandardChpStsh[2]`, `default`).
    pub(crate) fn name_private_use(
        mut self,
        cp_runs: &[(u32, u32, ChpProps)],
        styles: &[StyleDef],
        paragraphs: &[(u32, u32, u16)],
        default: Option<u16>,
    ) -> Self {
        self.plain_runs = cp_runs
            .iter()
            .filter(|(start, end, _)| end > start)
            .filter_map(|(start, end, props)| {
                let index = props
                    .ftc_other
                    .or_else(|| style_ftc_other(styles, props.istd_char?))?;
                Some((*start, *end, index))
            })
            .collect();
        self.plain_paragraphs = paragraphs
            .iter()
            .filter(|(start, end, _)| end > start)
            .filter_map(|&(start, end, istd)| Some((start, end, style_ftc_other(styles, istd)?)))
            .collect();
        self.plain_runs.sort_by_key(|&(start, ..)| start);
        self.plain_paragraphs.sort_by_key(|&(start, ..)| start);
        self.plain_default = default;
        self
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.other.is_empty()
            && self.paragraphs.is_empty()
            && self.ascii.is_empty()
            && self.placed.is_empty()
            && self.plain_default.is_none()
            && self.plain_runs.is_empty()
            && self.plain_paragraphs.is_empty()
    }

    /// The font of a private-use character at `cp` in no symbol font
    /// ([`Self::name_private_use`]).
    fn plain_font_at(&self, cp: u32) -> Option<u16> {
        if let Some(&(_, _, font)) = covering(&self.plain_runs, cp, |r| (r.0, r.1)) {
            return Some(font);
        }
        covering(&self.plain_paragraphs, cp, |r| (r.0, r.1))
            .map(|r| r.2)
            .or(self.plain_default)
    }

    /// The symbol font of a character at `cp` that is outside U+0020..U+007F.
    fn font_at(&self, cp: u32) -> Option<u16> {
        if let Some(&(_, _, font)) = covering(&self.other, cp, |r| (r.0, r.1)) {
            return font;
        }
        covering(&self.paragraphs, cp, |r| (r.0, r.1)).map(|r| r.2)
    }

    /// What the character `code` at `cp` reads as, and the name of its font,
    /// when it is in a symbol font or stands for a placed symbol; `None` when
    /// it is itself. `code` is the UTF-16 unit, or the byte of 8-bit text.
    ///
    /// The codes a symbol font has no picture for read as the space they are:
    /// 0x20 as U+0020, and a typed no-break space or soft hyphen as itself.
    pub(crate) fn symbol_at(&self, cp: u32, code: u16) -> Option<(char, Option<&Arc<str>>)> {
        let name = |font: u16| self.names.get(usize::from(font));
        if code == 0x28 {
            if let Some(&(_, _, font, code)) = covering(&self.placed, cp, |r| (r.0, r.1)) {
                return placed_symbol(code, name(font));
            }
        }
        let font = match code {
            0xA0 | 0xAD => None,
            0x21..=0x7F => covering(&self.ascii, cp, |r| (r.0, r.1)).map(|r| r.2),
            0x80..=0xFF | 0xF020..=0xF0FF => self.font_at(cp),
            _ => None,
        };
        let Some(font) = font else {
            // A private-use character in another font is itself, with its
            // font's name.
            let named = (0xF021..=0xF0FF).contains(&code);
            let name = named
                .then(|| self.plain_font_at(cp))
                .flatten()
                .and_then(name)?;
            return Some((char::from_u32(u32::from(code))?, Some(name)));
        };
        if code == 0xF020 {
            return Some((' ', None));
        }
        Some((private_use(code as u8), name(font)))
    }
}

/// The run of `runs`, sorted by start, that covers `cp`.
fn covering<T>(runs: &[T], cp: u32, range: impl Fn(&T) -> (u32, u32)) -> Option<&T> {
    let after = runs.partition_point(|r| range(r).0 <= cp);
    let run = runs.get(after.checked_sub(1)?)?;
    (cp < range(run).1).then_some(run)
}

/// `U+F000` plus a symbol font's code.
fn private_use(code: u8) -> char {
    char::from_u32(0xF000 + u32::from(code)).unwrap_or(char::REPLACEMENT_CHARACTER)
}

/// A `CSymbolOperand` ([MS-DOC] §2.9.47) as text: `xchar` is the character's
/// code in the font, with or without the `U+F000`; in a font that is no
/// symbol font it is the character itself. `None` when it is no character
/// that text can hold (a control character, half a surrogate pair).
fn placed_symbol(xchar: u16, font: Option<&Arc<str>>) -> Option<(char, Option<&Arc<str>>)> {
    let in_symbol_font = font.is_some_and(|name| is_symbol_font(name));
    match xchar {
        0x20 | 0xF020 => Some((' ', None)),
        0x21..=0xFF if in_symbol_font => Some((private_use(xchar as u8), font)),
        _ => char::from_u32(u32::from(xchar))
            .filter(|c| !c.is_control())
            .map(|c| (c, font)),
    }
}

/// Append the text of UTF-16 `units`, the first at character position
/// `first_cp`, with the symbols as [`SymbolRuns::symbol_at`] gives them, and
/// the position and font name of each to `fonts`.
pub(crate) fn push_utf16(
    out: &mut String,
    units: &[u16],
    first_cp: u32,
    symbols: &SymbolRuns,
    fonts: &mut Vec<(u32, Arc<str>)>,
) {
    if symbols.is_empty() {
        out.push_str(&String::from_utf16_lossy(units));
        return;
    }
    let mut from = 0;
    for (i, &unit) in units.iter().enumerate() {
        let cp = first_cp.wrapping_add(i as u32);
        if let Some((c, font)) = symbols.symbol_at(cp, unit) {
            out.push_str(&String::from_utf16_lossy(&units[from..i]));
            out.push(c);
            from = i + 1;
            fonts.extend(font.map(|name| (cp, Arc::clone(name))));
        }
    }
    out.push_str(&String::from_utf16_lossy(&units[from..]));
}

#[cfg(test)]
mod tests {
    use super::super::sprm::RareChpProps;
    use super::*;

    /// An `SttbfFfn` holding fonts named `names`.
    fn sttbf(names: &[&str]) -> Vec<u8> {
        let mut out = (names.len() as u16).to_le_bytes().to_vec();
        out.extend_from_slice(&0u16.to_le_bytes());
        for name in names {
            let mut ffn = vec![0u8; FFN_FIXED_LEN];
            for unit in name.encode_utf16().chain(std::iter::once(0)) {
                ffn.extend_from_slice(&unit.to_le_bytes());
            }
            out.push(ffn.len() as u8);
            out.extend_from_slice(&ffn);
        }
        out
    }

    fn names_of(table: &[u8], fc: u32, lcb: u32) -> Vec<String> {
        parse_font_names(table, fc, lcb)
            .iter()
            .map(|n| n.to_string())
            .collect()
    }

    fn names(names: &[&str]) -> Vec<Arc<str>> {
        names.iter().map(|&n| Arc::from(n)).collect()
    }

    #[test]
    fn test_font_names_are_read_from_the_table() {
        let fonts = ["Times New Roman", "Symbol", "Wingdings 2", "WEBDINGS"];
        let table = sttbf(&fonts);
        assert_eq!(names_of(&table, 0, table.len() as u32), fonts);
    }

    #[test]
    fn test_the_symbol_fonts_are_those_forms_draw_boxes_with() {
        for name in ["Wingdings", "Wingdings 2", "WINGDINGS2", "Webdings"] {
            assert!(is_symbol_font(name), "{name}");
        }
        for name in ["Symbol", "Wingdings 3", "Arial", ""] {
            assert!(!is_symbol_font(name), "{name}");
        }
    }

    #[test]
    fn test_the_table_is_read_at_its_offset_and_bounded_by_its_size() {
        let mut table = vec![0xAAu8; 10];
        let at = table.len() as u32;
        table.extend(sttbf(&["Symbol", "Wingdings"]));
        let size = (table.len() - 10) as u32;
        assert_eq!(names_of(&table, at, size), ["Symbol", "Wingdings"]);
        // A size that ends inside the second entry gives the first only.
        assert_eq!(names_of(&table, at, size - 6), ["Symbol"]);
    }

    #[test]
    fn test_a_damaged_table_gives_a_short_list_not_an_error() {
        assert!(parse_font_names(&[], 0, 100).is_empty());
        assert!(parse_font_names(&[1, 2, 3], 0, 3).is_empty());
        assert!(parse_font_names(&sttbf(&["Symbol"]), 500, 20).is_empty());
        // cData claims 30,000 fonts over a table that holds one.
        let mut table = sttbf(&["Symbol"]);
        table[0..2].copy_from_slice(&30_000u16.to_le_bytes());
        assert_eq!(names_of(&table, 0, table.len() as u32), ["Symbol"]);
        // An entry too short to hold the fixed part has no name.
        let short = [1u8, 0, 0, 0, 3, 1, 2, 3];
        assert_eq!(names_of(&short, 0, short.len() as u32), [""]);
    }

    /// A font table whose offset lies within the last bytes of the stream leaves
    /// fewer than the four header bytes after clamping: no panic, no fonts.
    #[test]
    fn test_a_font_table_at_the_very_end_of_the_stream_is_ignored() {
        let table = vec![0x55u8; 10];
        for fc in 0..=12u32 {
            for lcb in [0u32, 1, 3, 4, 5, 100, u32::MAX] {
                let _ = parse_font_names(&table, fc, lcb);
            }
        }
        assert!(parse_font_names(&table, 8, 100).is_empty());
        assert!(parse_font_names(&table, 9, 4).is_empty());
        assert!(parse_font_names(&table, u32::MAX, u32::MAX).is_empty());
    }

    fn props(ftc: Option<u16>) -> ChpProps {
        ChpProps {
            ftc_other: ftc,
            ..ChpProps::default()
        }
    }

    fn ascii(ftc: u16) -> ChpProps {
        ChpProps {
            ftc_ascii: Some(ftc),
            ..ChpProps::default()
        }
    }

    fn placing(font: u16, code: u16) -> ChpProps {
        ChpProps {
            rare: Some(Box::new(RareChpProps {
                symbol: Some((font, code)),
                ..RareChpProps::default()
            })),
            ..ChpProps::default()
        }
    }

    /// [`SymbolRuns::symbol_at`] with the name as a `&str`.
    fn at(symbols: &SymbolRuns, cp: u32, code: u16) -> Option<(char, Option<&str>)> {
        symbols
            .symbol_at(cp, code)
            .map(|(c, font)| (c, font.map(|n| &**n)))
    }

    #[test]
    fn test_runs_in_symbol_fonts_are_found_by_character_position() {
        let runs = [
            (0, 5, props(Some(1))),
            (5, 8, props(Some(0))),
            (8, 12, props(Some(2))),
            (12, 20, props(None)),
            (20, 25, props(Some(7))), // past the font table
        ];
        let fonts = names(&["Arial", "Webdings", "Wingdings"]);
        let symbols = SymbolRuns::from_runs(&runs, fonts, &[], &[]);
        for (cp, font) in [
            (0, Some(1)),
            (4, Some(1)),
            (5, None),
            (8, Some(2)),
            (11, Some(2)),
            (12, None),
            (22, None),
        ] {
            assert_eq!(symbols.font_at(cp), font, "{cp}");
        }
        let plain = SymbolRuns::from_runs(&runs, names(&["Arial", "Symbol"]), &[], &[]);
        assert!(plain.is_empty());
    }

    /// A private-use character in a font that is no symbol font is itself,
    /// with the name of its font: its run's, else its paragraph style's, else
    /// the document's default. A symbol font's are read as before, and a
    /// private-use space or a code outside the range has no name.
    #[test]
    fn test_private_use_characters_in_other_fonts_have_their_font() {
        let fonts = names(&["Serif One", "Wingdings", "Serif Two", "Serif Three"]);
        let runs = [
            (0, 4, props(Some(2))),
            (4, 8, props(None)),
            (8, 12, props(Some(1))),
        ];
        let styles = vec![
            StyleDef::default(),
            StyleDef {
                own_ftc_other: Some(3),
                ..StyleDef::default()
            },
        ];
        let paragraphs = [(4, 6, 1)];
        let symbols = SymbolRuns::from_runs(&runs, fonts, &styles, &paragraphs).name_private_use(
            &runs,
            &styles,
            &paragraphs,
            Some(0),
        );
        assert_eq!(at(&symbols, 1, 0xF0A8), Some(('\u{f0a8}', Some("Serif Two"))));
        assert_eq!(at(&symbols, 5, 0xF0A8), Some(('\u{f0a8}', Some("Serif Three"))));
        assert_eq!(at(&symbols, 7, 0xF0A8), Some(('\u{f0a8}', Some("Serif One"))));
        assert_eq!(at(&symbols, 20, 0xF06F), Some(('\u{f06f}', Some("Serif One"))));
        assert_eq!(at(&symbols, 9, 0xF0A8), Some(('\u{f0a8}', Some("Wingdings"))));
        assert_eq!(at(&symbols, 1, 0xF020), None);
        assert_eq!(at(&symbols, 1, 0xA8), None);
        assert_eq!(at(&symbols, 1, 0xE0A8), None);
        // No default and no font stated: no name, the character itself.
        let unnamed = SymbolRuns::from_runs(&[], names(&["Serif One"]), &[], &[]).name_private_use(
            &[],
            &[],
            &[],
            None,
        );
        assert_eq!(at(&unnamed, 1, 0xF0A8), None);
        // A default past the font table names nothing.
        let past = SymbolRuns::from_runs(&[], names(&["Serif One"]), &[], &[]).name_private_use(
            &[],
            &[],
            &[],
            Some(9),
        );
        assert_eq!(at(&past, 1, 0xF0A8), None);
    }

    /// The private-use characters and the plain codes of a symbol font read
    /// the same, the font of each range from its own index.
    #[test]
    fn test_private_use_and_plain_codes_read_alike() {
        let fonts = names(&["Arial", "Wingdings", "Wingdings 2"]);
        let both = ChpProps {
            ftc_other: Some(1),
            ..ascii(2)
        };
        let symbols = SymbolRuns::from_runs(&[(0, 4, both), (4, 8, ascii(0))], fonts, &[], &[]);
        let box_ = ('\u{F0A8}', Some("Wingdings"));
        assert_eq!(at(&symbols, 1, 0xF0A8), Some(box_));
        assert_eq!(at(&symbols, 1, 0x00A8), Some(box_));
        assert_eq!(at(&symbols, 1, 0x0052), Some(('\u{F052}', Some("Wingdings 2"))));
        // Spaces, controls and characters no font's code stands for.
        assert_eq!(at(&symbols, 1, 0xF020), Some((' ', None)));
        for code in [
            0x20, 0x0D, 0x07, 0x13, 0xA0, 0xAD, 0x25A1, 0x4E00, 0xF100, 0xF01F,
        ] {
            assert_eq!(at(&symbols, 1, code), None, "{code:#x}");
        }
        // A run in another font, and past every run.
        for cp in [5, 9] {
            for code in [0x52, 0xA8, 0xF0A8] {
                assert_eq!(at(&symbols, cp, code), None, "{cp} {code:#x}");
            }
        }
    }

    #[test]
    fn test_a_placed_symbol_stands_for_the_parenthesis_of_its_run() {
        let runs = [
            (0, 1, placing(1, 0xF0A8)),
            (1, 2, placing(1, 0x00A8)),
            (2, 3, placing(0, 0x25A1)),
            (3, 4, placing(2, 0xF0B7)),
            (4, 5, placing(9, 0xF0A8)),
            (5, 6, placing(1, 0xF020)),
            (6, 7, placing(1, 0xD800)),
            (7, 8, placing(1, 0x0007)),
        ];
        let symbols =
            SymbolRuns::from_runs(&runs, names(&["Arial", "Wingdings", "Symbol"]), &[], &[]);
        let expected = [
            Some(('\u{F0A8}', Some("Wingdings"))),
            Some(('\u{F0A8}', Some("Wingdings"))),
            Some(('\u{25A1}', Some("Arial"))),
            Some(('\u{F0B7}', Some("Symbol"))),
            Some(('\u{F0A8}', None)), // past the font table
            Some((' ', None)),
            None, // half a surrogate pair
            None, // a control character
        ];
        for (cp, symbol) in expected.into_iter().enumerate() {
            assert_eq!(at(&symbols, cp as u32, 0x28), symbol, "{cp}");
        }
        assert_eq!(at(&symbols, 0, 0x29), None); // not the placeholder
        assert_eq!(at(&symbols, 8, 0x28), None); // a parenthesis of its own
    }

    #[test]
    fn test_utf16_text_is_rewritten_around_the_symbols() {
        let symbols =
            SymbolRuns::from_runs(&[(10, 12, props(Some(0)))], names(&["Wingdings"]), &[], &[]);
        let (mut out, mut fonts) = (String::new(), Vec::new());
        push_utf16(&mut out, &[0x61, 0x61, 0xF0B7, 0x62], 9, &symbols, &mut fonts);
        assert_eq!(out, "aa\u{F0B7}b");
        assert_eq!(fonts, [(11, Arc::from("Wingdings"))]);
        let (mut plain, mut none) = (String::new(), Vec::new());
        push_utf16(&mut plain, &[0xD83D, 0xDE00, 0xF0B7], 0, &SymbolRuns::none(), &mut none);
        assert_eq!(plain, "\u{1F600}\u{F0B7}"); // a surrogate pair and an untouched unit
        assert!(none.is_empty());
    }

    fn style(base: Option<u16>, ftc: Option<u16>) -> StyleDef {
        StyleDef {
            base,
            own_ftc_other: ftc,
            ..StyleDef::default()
        }
    }

    #[test]
    fn test_a_paragraph_style_font_reaches_runs_that_state_none() {
        // istd 1 sets font 1 (Webdings); istd 2 is based on it; istd 0 sets none.
        let styles = [
            style(None, None),
            style(None, Some(1)),
            style(Some(1), None),
        ];
        let paragraphs = [(0, 10, 2), (10, 20, 0)];
        let runs = [
            (0, 4, props(None)),
            (4, 6, props(Some(0))), // a run of its own, in no symbol font
        ];
        let symbols =
            SymbolRuns::from_runs(&runs, names(&["Arial", "Webdings"]), &styles, &paragraphs);
        assert_eq!(symbols.font_at(2), Some(1), "inherited through the base");
        assert_eq!(symbols.font_at(5), None, "the run's own font wins");
        assert_eq!(symbols.font_at(8), Some(1));
        assert_eq!(symbols.font_at(12), None, "a paragraph whose style names no font");
        assert!(!symbols.is_empty());
    }

    #[test]
    fn test_a_character_style_font_wins_over_the_paragraph_style() {
        let styles = [
            style(None, None),
            style(None, Some(1)),
            style(None, Some(2)),
        ];
        let runs = [(
            0,
            4,
            ChpProps {
                istd_char: Some(2),
                ..ChpProps::default()
            },
        )];
        let fonts = names(&["Arial", "Webdings", "Wingdings"]);
        let symbols = SymbolRuns::from_runs(&runs, fonts, &styles, &[(0, 10, 1)]);
        assert_eq!(symbols.font_at(1), Some(2));
        assert_eq!(symbols.font_at(6), Some(1));
    }

    #[test]
    fn test_a_cyclic_style_chain_gives_no_font() {
        let styles = [style(Some(1), None), style(Some(0), None)];
        let symbols = SymbolRuns::from_runs(&[], names(&["Webdings"]), &styles, &[(0, 10, 0)]);
        assert!(symbols.is_empty());
    }

    /// A font table of fonts with the given character sets.
    fn table_with_charsets(sets: &[u8]) -> Vec<u8> {
        let mut out = (sets.len() as u16).to_le_bytes().to_vec();
        out.extend_from_slice(&0u16.to_le_bytes());
        for &chs in sets {
            let mut ffn = vec![0u8; FFN_FIXED_LEN];
            ffn[3] = chs;
            ffn.extend_from_slice(&[b'A', 0, 0, 0]);
            out.push(ffn.len() as u8);
            out.extend_from_slice(&ffn);
        }
        out
    }

    #[test]
    fn test_the_language_follows_the_character_set_most_fonts_declare() {
        let lang = |sets: &[u8]| {
            let t = table_with_charsets(sets);
            language_from_font_charsets(&t, 0, t.len() as u32)
        };
        assert_eq!(lang(&[0xCC, 0xCC, 0x00]), Some((0xCC, 0x0419)));
        // Western, symbol, OEM and default sets name no other language.
        assert_eq!(lang(&[0x00, 0x01, 0x02, 0xFF]), None);
        // The most named wins; the first named wins a tie.
        assert_eq!(lang(&[0xA1, 0xB1, 0xB1]), Some((0xB1, 0x040D)));
        assert_eq!(lang(&[0xA1, 0xB1]), Some((0xA1, 0x0408)));
        assert_eq!(lang(&[]), None);
    }

    #[test]
    fn test_a_damaged_font_table_gives_no_language_and_no_panic() {
        let t = table_with_charsets(&[0xCC, 0xCC]);
        for cut in 0..t.len() {
            let _ = language_from_font_charsets(&t[..cut], 0, cut as u32);
        }
        assert_eq!(language_from_font_charsets(&t, u32::MAX, u32::MAX), None);
    }
}
