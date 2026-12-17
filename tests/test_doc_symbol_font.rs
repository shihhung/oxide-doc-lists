//! Text in a symbol font in a `.doc`.
//!
//! Wingdings, Wingdings 2 and Webdings draw pictures (boxes, ticks) for the
//! codes of ordinary characters. A file places one with `sprmCSymbol`, types it
//! as a private-use character (`U+F000` plus the code) or types its plain code
//! ([MS-DOC] 2.6.1). Each reads as the private-use character, a span of its
//! own with the font's name; what the font draws is the caller's to say.

mod common;

use common::{
    FibTweaks, Para, Style, Subdocs, build_doc_from_streams, build_doc_streams,
    build_streams_with_styles, default_limits, style_sheet, with_char_runs,
};
use office_oxide::ir::{Element, InlineContent, TextSpan};
use office_oxide::{Document, DocumentFormat};
use std::io::Cursor;

/// An `SttbfFfn` ([MS-DOC] 2.9.286) holding fonts named `names`: `cData`,
/// `cbExtra` (0), then each `FFN` behind a one-byte length. An `FFN` is 39
/// fixed bytes (`ffid`, `wWeight`, `chs`, `ixchSzAlt`, `panose`, `fs`) and the
/// UTF-16 name, null-terminated.
fn sttbf_ffn(names: &[&str]) -> Vec<u8> {
    let mut out = (names.len() as u16).to_le_bytes().to_vec();
    out.extend_from_slice(&0u16.to_le_bytes());
    for name in names {
        let mut ffn = vec![0u8; 39];
        for unit in name.encode_utf16().chain(std::iter::once(0)) {
            ffn.extend_from_slice(&unit.to_le_bytes());
        }
        out.push(ffn.len() as u8);
        out.extend_from_slice(&ffn);
    }
    out
}

/// A document of one paragraph, `text`, whose first character is a run with
/// `sprmCRgFtc2` = `ftc`, in a document whose font table holds `fonts`.
fn doc_with_first_char_in_font(text: &'static str, fonts: &[&str], ftc: u16) -> Vec<u8> {
    let tweaks = FibTweaks {
        chpx_runs: 1,
        chpx_grpprl: [&[0x51u8, 0x4A][..], &ftc.to_le_bytes()].concat(),
        ..FibTweaks::default()
    };
    let (mut word, mut table) = build_doc_streams(
        &[Para {
            text,
            terminator: '\r',
            grpprl: Vec::new(),
        }],
        &Subdocs::default(),
        tweaks,
    );
    set_fonts(&mut word, &mut table, fonts);
    build_doc_from_streams(&word, &table)
}

fn text_of(bytes: Vec<u8>) -> String {
    Document::from_reader(Cursor::new(bytes), DocumentFormat::Doc)
        .unwrap()
        .plain_text()
}

/// Point the FIB at a font table of `fonts`.
fn set_fonts(word: &mut [u8], table: &mut Vec<u8>, fonts: &[&str]) {
    let ffn = sttbf_ffn(fonts);
    word[0x112..0x116].copy_from_slice(&(table.len() as u32).to_le_bytes()); // fcSttbfFfn
    word[0x116..0x11A].copy_from_slice(&(ffn.len() as u32).to_le_bytes()); // lcbSttbfFfn
    table.extend_from_slice(&ffn);
}

const FONTS: [&str; 4] = ["Arial", "Wingdings", "Wingdings 2", "Webdings"];

/// One paragraph, `text`, with the character runs `runs` (`with_char_runs`)
/// and the fonts of [`FONTS`], opened.
fn doc_with_runs(text: &'static str, runs: &[(usize, Vec<u8>)]) -> Document {
    let paras = [Para {
        text,
        terminator: '\r',
        grpprl: Vec::new(),
    }];
    let (mut word, mut table) =
        build_doc_streams(&paras, &Subdocs::default(), FibTweaks::default());
    set_fonts(&mut word, &mut table, &FONTS);
    with_char_runs(&mut word, &mut table, runs);
    let bytes = build_doc_from_streams(&word, &table);
    Document::from_reader(Cursor::new(bytes), DocumentFormat::Doc).unwrap()
}

/// `sprmCRgFtc0`, `sprmCRgFtc2` and `sprmCSymbol` ([MS-DOC] 2.6.1).
fn ascii_font(ftc: u8) -> Vec<u8> {
    vec![0x4F, 0x4A, ftc, 0]
}
fn other_font(ftc: u8) -> Vec<u8> {
    vec![0x51, 0x4A, ftc, 0]
}
fn placed(ftc: u8, code: u16) -> Vec<u8> {
    [&[0x09, 0x6A, ftc, 0][..], &code.to_le_bytes()].concat()
}

/// The spans of every paragraph and heading, in order.
fn spans(doc: &Document) -> Vec<TextSpan> {
    let ir = doc.to_ir();
    let mut out = Vec::new();
    for element in ir.sections.iter().flat_map(|s| &s.elements) {
        let content = match element {
            Element::Paragraph(p) => &p.content,
            Element::Heading(h) => &h.content,
            _ => continue,
        };
        out.extend(content.iter().filter_map(|c| match c {
            InlineContent::Text(t) => Some(t.clone()),
            _ => None,
        }));
    }
    out
}

/// Each span's text and font name.
fn named(spans: &[TextSpan]) -> Vec<(&str, Option<&str>)> {
    spans
        .iter()
        .map(|s| (s.text.as_str(), s.font_name.as_deref()))
        .collect()
}

/// The three ways of writing a symbol read alike, each symbol a span of its
/// own between spans of plain text that carry no font name.
#[test]
fn test_each_way_of_writing_a_symbol_gives_its_code_and_font() {
    let _defaults = default_limits();
    let doc = doc_with_runs(
        "( placed, \u{F0A8} private, R plain, \u{FE} high.",
        &[
            (1, placed(1, 0xF0A8)),
            (9, Vec::new()),
            (1, other_font(1)),
            (10, Vec::new()),
            (1, ascii_font(2)),
            (8, Vec::new()),
            (1, other_font(1)),
        ],
    );
    assert_eq!(
        named(&spans(&doc)),
        [
            ("\u{F0A8}", Some("Wingdings")),
            (" placed, ", None),
            ("\u{F0A8}", Some("Wingdings")),
            (" private, ", None),
            ("\u{F052}", Some("Wingdings 2")),
            (" plain, ", None),
            ("\u{F0FE}", Some("Wingdings")),
            (" high.", None),
        ]
    );
}

/// Symbols side by side in one run are still a span each.
#[test]
fn test_neighbouring_symbols_are_spans_of_their_own() {
    let _defaults = default_limits();
    let doc = doc_with_runs("RRR and more.", &[(3, ascii_font(2))]);
    let spans = spans(&doc);
    let symbol = ("\u{F052}", Some("Wingdings 2"));
    assert_eq!(named(&spans), [symbol, symbol, symbol, (" and more.", None)]);
}

/// Text in an ordinary font keeps its characters, whatever they are, and a
/// symbol font's name on a run says nothing of the range it is not for. A
/// private-use character whose font is known is a span of its own with the
/// font's name: the caller tells from the font what is shown (an ordinary font
/// may draw its missing-glyph box). Here only a run's own font says it: the
/// document has no style sheet, so no default font.
#[test]
fn test_text_outside_a_symbol_font_is_untouched() {
    let _defaults = default_limits();
    let text = "R( \u{F0A8}\u{FE}\u{25A1} and more.";
    let named_in = |font| {
        vec![
            ("R( ", None),
            ("\u{F0A8}", Some(font)),
            ("\u{FE}\u{25A1} and more.", None),
        ]
    };
    for (runs, expected) in [
        (vec![(6, ascii_font(0))], vec![(text, None)]),
        (vec![(6, other_font(0))], named_in("Arial")),
        (vec![(2, other_font(1))], vec![(text, None)]), // the first two are ASCII
        (vec![(3, Vec::new()), (2, ascii_font(1))], vec![(text, None)]), // the next two are not
    ] {
        let doc = doc_with_runs(text, &runs);
        assert_eq!(named(&spans(&doc)), expected, "{runs:?}");
    }
}

/// A symbol is one position in the text, so what follows it keeps its own: a
/// strikethrough three symbols on covers the characters it did in the file.
#[test]
fn test_symbols_do_not_shift_what_follows_them() {
    let _defaults = default_limits();
    let doc = doc_with_runs(
        "(\u{F0B7}R one two three.",
        &[
            (1, placed(1, 0xF0FE)),
            (1, other_font(1)), // 0xB7: a character past U+FFFF in Unicode
            (1, ascii_font(2)),
            (5, Vec::new()),
            (3, vec![0x37, 0x08, 0x01]), // sprmCFStrike
        ],
    );
    let all = spans(&doc);
    let struck: Vec<&str> = all
        .iter()
        .filter(|s| s.strikethrough)
        .map(|s| s.text.as_str())
        .collect();
    assert_eq!(struck, ["two"]);
    let paragraphs = doc.as_doc().unwrap().paragraph_list_info();
    assert_eq!(paragraphs[0].text, "\u{F0FE}\u{F0B7}\u{F052} one two three.");
    assert_eq!(paragraphs[0].cp_end, 19);
}

/// A hidden symbol is left out, as hidden text is, and the symbol after it
/// keeps its own font.
#[test]
fn test_a_hidden_symbol_is_left_out() {
    let _defaults = default_limits();
    let hidden = [placed(1, 0xF0A8), vec![0x3C, 0x08, 0x01]].concat(); // sprmCFVanish
    let doc = doc_with_runs("(( kept.", &[(1, hidden), (1, placed(3, 0xF063))]);
    assert_eq!(named(&spans(&doc)), [("\u{F063}", Some("Webdings")), (" kept.", None)]);
}

/// A placed symbol reads so even when the font table names no symbol font.
#[test]
fn test_a_symbol_placed_from_an_ordinary_font_is_its_character() {
    let _defaults = default_limits();
    let doc = doc_with_runs("( kept.", &[(1, placed(0, 0x25A1))]);
    assert_eq!(named(&spans(&doc)), [("\u{25A1}", Some("Arial")), (" kept.", None)]);
}

#[test]
fn test_a_run_in_another_font_keeps_its_private_use_character() {
    let _defaults = default_limits();
    let bytes = doc_with_first_char_in_font("\u{F06D}M", &["Times New Roman", "Symbol"], 0);
    assert!(text_of(bytes).contains("\u{F06D}M"));
}

#[test]
fn test_a_font_index_past_the_table_is_ignored() {
    let _defaults = default_limits();
    let bytes = doc_with_first_char_in_font("\u{F06D}M", &["Symbol"], 9);
    assert!(text_of(bytes).contains("\u{F06D}M"));
}

/// Every surface has the same character for the symbol.
#[test]
fn test_every_surface_reads_the_symbol_alike() {
    let _defaults = default_limits();
    let doc = doc_with_runs("R and more", &[(1, ascii_font(2))]);
    for out in [doc.plain_text(), doc.to_markdown(), doc.to_html()] {
        assert!(out.contains('\u{F052}') && !out.contains('R'), "{out}");
    }
}

/// The spans of a paragraph of two private-use characters and `M` in each of
/// the styles `istds`, with a font table of Times New Roman, Webdings and
/// Wingdings. Styles: 0 Normal; 1 a paragraph style in Webdings; 2 a paragraph
/// style based on 1; 3 a character style in Wingdings. `chpx` is the grpprl of
/// the one run over the first character.
fn styled_doc(istds: &[u16], chpx: Vec<u8>) -> Vec<TextSpan> {
    let paras: Vec<Para> = istds
        .iter()
        .map(|_| Para {
            text: "\u{F0FC}\u{F06D}M",
            terminator: '\r',
            grpprl: Vec::new(),
        })
        .collect();
    let stsh = style_sheet(&[
        Style::new(0, "Normal"),
        Style::based_on("Web", 0).font(1),
        Style::based_on("Web Too", 1),
        Style::based_on("Wing", 0).kind(2).font(2),
    ]);
    let tweaks = FibTweaks {
        chpx_runs: usize::from(!chpx.is_empty()),
        chpx_grpprl: chpx,
        ..FibTweaks::default()
    };
    let (mut word, mut table) = build_streams_with_styles(&paras, istds, &stsh, tweaks);
    set_fonts(&mut word, &mut table, &["Times New Roman", "Webdings", "Wingdings"]);
    let bytes = build_doc_from_streams(&word, &table);
    let doc = Document::from_reader(Cursor::new(bytes), DocumentFormat::Doc).unwrap();
    spans(&doc)
}

#[test]
fn test_a_paragraph_style_in_a_symbol_font_reaches_runs_that_state_no_font() {
    let _defaults = default_limits();
    let spans = styled_doc(&[0, 1, 2], Vec::new());
    let web = [
        ("\u{F0FC}", Some("Webdings")),
        ("\u{F06D}", Some("Webdings")),
        ("M", None),
    ];
    // Normal names no font: its private-use characters are in the document's
    // default, the first of the font table; a style based on a symbol style
    // inherits its.
    let normal = [
        ("\u{F0FC}", Some("Times New Roman")),
        ("\u{F06D}", Some("Times New Roman")),
        ("M", None),
    ];
    assert_eq!(named(&spans), [&normal[..], &web, &web].concat());
}

#[test]
fn test_a_run_font_or_character_style_beats_the_paragraph_style() {
    let _defaults = default_limits();
    let rest = [("\u{F06D}", Some("Webdings")), ("M", None)];
    // The first character's own font is Times New Roman (index 0).
    let own = styled_doc(&[1], other_font(0));
    assert_eq!(named(&own), [&[("\u{F0FC}", Some("Times New Roman"))][..], &rest].concat());
    // The first character applies the Wingdings character style (istd 3).
    let character_style = styled_doc(&[1], vec![0x30, 0x4A, 0x03, 0x00]);
    assert_eq!(
        named(&character_style),
        [&[("\u{F0FC}", Some("Wingdings"))][..], &rest].concat()
    );
}

/// Runs that differ only in the font table index or the character style they
/// name show nowhere in a text span: they stay one span.
#[test]
fn test_runs_that_differ_only_in_font_or_character_style_stay_one_span() {
    let _defaults = default_limits();
    for grpprl in [
        vec![0x30u8, 0x4A, 0x01, 0x00],
        vec![0x51u8, 0x4A, 0x01, 0x00],
    ] {
        let paras = vec![Para {
            text: Box::leak("x".repeat(99).into_boxed_str()),
            terminator: '\r',
            grpprl: Vec::new(),
        }];
        let tweaks = FibTweaks {
            chpx_runs: 30,
            chpx_grpprl: grpprl,
            ..FibTweaks::default()
        };
        let (word, table) = build_doc_streams(&paras, &Subdocs::default(), tweaks);
        let doc = Document::from_reader(
            Cursor::new(build_doc_from_streams(&word, &table)),
            DocumentFormat::Doc,
        )
        .unwrap();
        let ir = doc.to_ir();
        let spans: usize = ir
            .sections
            .iter()
            .flat_map(|s| &s.elements)
            .map(|e| match e {
                office_oxide::ir::Element::Paragraph(p) => p.content.len(),
                _ => 0,
            })
            .sum();
        assert_eq!(spans, 1);
    }
}
