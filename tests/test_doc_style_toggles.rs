//! Strikethrough and hidden text a `.doc`'s styles give, read through the
//! public API: a run's own `0x80` and `0x81` ToggleOperands are relative to
//! the style applied to it ([MS-DOC] ToggleOperand), the paragraph style then
//! the character style its `sprmCIstd` names ([MS-DOC] §2.4.6.6). Built in
//! code.

mod common;

use std::io::Cursor;

use common::{
    FibTweaks, Para, Style, build_doc_with_styles, build_streams_with_styles, cfb_with_streams,
    prose_grpprl, style_sheet,
};
use office_oxide::doc::DocDocument;
use office_oxide::ir::{Element, InlineContent};
use office_oxide::{Document, DocumentFormat};

const STRIKE_ON: &[u8] = &[0x37, 0x08, 0x01];
const STRIKE_FLIP: &[u8] = &[0x37, 0x08, 0x81];
const VANISH_ON: &[u8] = &[0x3C, 0x08, 0x01];

fn paras(texts: &[&'static str]) -> Vec<Para> {
    texts
        .iter()
        .map(|&text| Para {
            text,
            terminator: '\r',
            grpprl: prose_grpprl(),
        })
        .collect()
}

/// Each paragraph's text, struck characters inside `[` `]`.
fn struck(bytes: Vec<u8>) -> Vec<String> {
    let doc = Document::from_reader(Cursor::new(bytes), DocumentFormat::Doc).expect("parses");
    let mut out = Vec::new();
    for element in doc.to_ir().sections.iter().flat_map(|s| &s.elements) {
        // A short first line is read as a heading; either way, its spans.
        let content = match element {
            Element::Paragraph(p) => &p.content,
            Element::Heading(h) => &h.content,
            _ => continue,
        };
        let mut line = String::new();
        for c in content {
            if let InlineContent::Text(t) = c {
                if t.strikethrough {
                    line.push_str(&format!("[{}]", t.text));
                } else {
                    line.push_str(&t.text);
                }
            }
        }
        out.push(line);
    }
    out
}

fn open(bytes: Vec<u8>) -> DocDocument {
    DocDocument::from_reader(Cursor::new(bytes)).expect("parses")
}

/// Normal (istd 0), a struck paragraph style (1), a paragraph style based on
/// it (2), a character style whose own strikethrough is `0x81` (3), and a
/// hidden paragraph style (4).
fn sheet() -> Vec<u8> {
    style_sheet(&[
        Style::new(0, "Normal"),
        Style::based_on("Struck", 0).chpx(STRIKE_ON),
        Style::based_on("Struck child", 1),
        Style::new(0x0FFE, "Negates").kind(2).chpx(STRIKE_FLIP),
        Style::based_on("Hidden", 0).chpx(VANISH_ON),
    ])
}

/// A paragraph style's strikethrough reaches the text that has no run of
/// its own, and its style's child's too; Normal's text is not struck.
#[test]
fn test_a_paragraph_styles_strikethrough_reaches_its_text() {
    let bytes = build_doc_with_styles(&paras(&["plain", "struck", "child"]), &[0, 1, 2], &sheet());
    assert_eq!(struck(bytes), ["plain", "[struck]", "[child]"]);
}

/// A run's `0x81` negates its style's value: off in a struck paragraph.
/// The first two characters carry the run; the rest of the paragraph has
/// no run and takes its style's value.
#[test]
fn test_a_runs_0x81_negates_its_paragraph_styles_value() {
    let tweaks = FibTweaks {
        chpx_runs: 2,
        chpx_grpprl: STRIKE_FLIP.to_vec(),
        ..Default::default()
    };
    let (word_doc, table) =
        build_streams_with_styles(&paras(&["struck", "plain"]), &[1, 0], &sheet(), tweaks);
    let bytes = cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]);
    assert_eq!(struck(bytes), ["st[ruck]", "plain"]);
}

/// A character style applies over its paragraph style: its own `0x81`
/// over a struck paragraph style gives no line (Word's `.doc` of a paragraph
/// and a character style both struck shows none).
#[test]
fn test_a_character_style_applies_over_the_paragraph_style() {
    let tweaks = FibTweaks {
        chpx_runs: 3,
        chpx_grpprl: vec![0x30, 0x4A, 3, 0], // sprmCIstd 3
        ..Default::default()
    };
    let (word_doc, table) = build_streams_with_styles(&paras(&["struck"]), &[1], &sheet(), tweaks);
    let bytes = cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]);
    assert_eq!(struck(bytes), ["str[uck]"]);
}

/// A hidden paragraph style hides its text.
#[test]
fn test_a_hidden_paragraph_style_hides_its_text() {
    let doc = open(build_doc_with_styles(&paras(&["shown", "hidden"]), &[0, 4], &sheet()));
    assert!(doc.plain_text().contains("shown"));
    assert!(!doc.plain_text().contains("hidden"));
    assert!(doc.character_pages_unread().all_read());
}

/// Styles whose values are not known — a paragraph style the sheet does
/// not hold, or a chain that comes back to itself — are reported; a file
/// with no style sheet at all has styles that set nothing.
#[test]
fn test_styles_whose_values_are_not_known_are_reported() {
    let outside = open(build_doc_with_styles(&paras(&["text"]), &[9], &sheet()));
    assert!(outside.character_pages_unread().styles_unresolved);

    let cyclic = style_sheet(&[
        Style::new(0, "Normal"),
        Style::based_on("A", 2).chpx(STRIKE_ON),
        Style::based_on("B", 1),
    ]);
    let doc = open(build_doc_with_styles(&paras(&["text"]), &[1], &cyclic));
    assert!(doc.character_pages_unread().styles_unresolved);
    assert!(!doc.character_pages_unread().all_read());

    let none = open(build_doc_with_styles(&paras(&["text"]), &[0], &[]));
    assert!(!none.character_pages_unread().styles_unresolved);
}
