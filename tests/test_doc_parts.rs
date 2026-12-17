//! What a `.doc` holds beside its main text, through the public API: text boxes,
//! pictures, notes, headers and footers with their places, and the page count.
//! Built in code.

mod common;

use std::io::Cursor;

use common::*;
use office_oxide::doc::{DocDocument, ImageFormat, Placement};
use office_oxide::ir::Element;

fn open(bytes: Vec<u8>) -> DocDocument {
    DocDocument::from_reader(Cursor::new(bytes)).expect("parses")
}

fn para(text: &'static str) -> Para {
    Para {
        text,
        terminator: '\r',
        grpprl: Vec::new(),
    }
}

/// The text of some of the stories' paragraphs.
fn texts(doc: &DocDocument, paragraphs: &std::ops::Range<usize>) -> Vec<String> {
    doc.story_paragraph_list_info()[paragraphs.clone()]
        .iter()
        .map(|p| p.text.clone())
        .collect()
}

/// The text each field's place points at, as long as its result.
fn results(
    doc: &DocDocument,
    fields: &[(String, String)],
    places: &[Option<(usize, usize)>],
) -> Vec<String> {
    let stories = doc.story_paragraph_list_info();
    fields
        .iter()
        .zip(places)
        .map(|((_, result), place)| {
            let (paragraph, at) = place.unwrap();
            stories[paragraph]
                .text
                .chars()
                .skip(at)
                .take(result.chars().count())
                .collect()
        })
        .collect()
}

/// The text before a place in the main text, and its paragraph.
fn before(doc: &DocDocument, (paragraph, chars): (usize, usize)) -> (usize, String) {
    let text = &doc.paragraph_list_info()[paragraph].text;
    (paragraph, text.chars().take(chars).collect())
}

#[test]
fn test_text_boxes_have_their_paragraphs_and_the_place_of_their_shape() {
    let _defaults = default_limits();
    let doc = open(parts_sample().build());
    let boxes = &doc.parts().text_boxes;
    // The reusable entry and the one that ends the list are no boxes.
    assert_eq!(boxes.len(), 3);
    assert_eq!(texts(&doc, &boxes[0].paragraphs), ["Box one", "line two"]);
    let place = boxes[0].anchor.unwrap();
    assert!(!boxes[0].header && !place.header);
    assert_eq!(before(&doc, place.paragraph.unwrap()), (0, "i text ".into()));
    // In a group in a group in a cell: the outermost group's place.
    let place = boxes[1].anchor.unwrap();
    assert_eq!(before(&doc, place.paragraph.unwrap()), (1, "cell ".into()));
    assert!(doc.paragraph_list_info()[1].in_table);
    // The header's: in the first page's header, and only a page number.
    assert!(boxes[2].header);
    assert_eq!(boxes[2].fields, [("PAGE".to_string(), "7".to_string())]);
    assert_eq!(results(&doc, &boxes[2].fields, &boxes[2].field_places), ["7"]);
    let place = boxes[2].anchor.unwrap();
    assert!(place.header);
    assert_eq!((place.paragraph, place.header_story), (None, Some((0, 4))));
}

/// A box's paragraphs become elements as the main text's do, its table a table.
#[test]
fn test_a_table_in_a_text_box_is_a_table() {
    let _defaults = default_limits();
    let doc = open(parts_sample().build());
    let range = doc.parts().text_boxes[1].paragraphs.clone();
    let elements = doc.story_elements(range);
    assert!(
        matches!(&elements[..], [Element::Table(t), Element::Paragraph(_)] if t.rows.len() == 1),
        "{elements:?}"
    );
    assert!(doc.story_elements(5..9999).is_empty());
}

#[test]
fn test_an_empty_text_box_and_one_without_a_shape_are_kept() {
    let _defaults = default_limits();
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}text")];
    doc.stories[5] = vec![para(""), para("lost"), para("")];
    doc.tables = vec![
        (40, plcf_spa(&[(0, 100)], doc.size(0))),
        (50, art_content(&[], &[art_shape(202, 100, 0, &[(0x80, 1)])], &[])),
        (56, plcf_txbx(&[(1, 100, false), (5, 999, false)])),
    ];
    let doc = open(doc.build());
    let boxes = &doc.parts().text_boxes;
    assert_eq!(boxes.len(), 2);
    assert_eq!(texts(&doc, &boxes[0].paragraphs), [""]);
    assert_eq!(boxes[0].anchor.unwrap().paragraph, Some((0, 0)));
    assert_eq!(texts(&doc, &boxes[1].paragraphs), ["lost"]);
    assert_eq!(boxes[1].anchor, None);
}

/// Characters that leave no text (a field's instruction, deleted text, marks)
/// do not count, and a symbol or a character past U+FFFF counts as one.
#[test]
fn test_a_place_counts_the_characters_of_the_paragraphs_text() {
    let _defaults = default_limits();
    let mut doc = PartsDoc::default();
    // A surrogate pair is two units of the file; the builder writes one unit a
    // character, so the pair is patched in.
    doc.stories[0] = vec![
        para("first."),
        para("gone(\u{13}PAGE\u{14}9\u{15}\u{1F}PQ\u{13}eq \\o\\ac(○,4)\u{15}\u{8}tail"),
    ];
    doc.runs = vec![
        (7, Vec::new()),
        (4, vec![0x00, 0x08, 1]),                // sprmCFRMarkDel
        (1, vec![0x09, 0x6A, 0, 0, 0xA8, 0xF0]), // sprmCSymbol
    ];
    let at = doc.cp(0, "\u{8}");
    doc.tables = vec![
        (40, plcf_spa(&[(at, 100)], doc.size(0))),
        (50, art_content(&[], &[art_shape(1, 100, 0, &[])], &[])),
    ];
    let [mut word, table, _] = doc.streams();
    let pq = word.windows(4).position(|w| w == b"P\0Q\0").unwrap();
    word[pq..pq + 4].copy_from_slice(&[0x3D, 0xD8, 0x00, 0xDE]); // U+1F600
    let doc = open(cfb_with_streams(&[("WordDocument", &word), ("0Table", &table)]));
    let drawing = &doc.parts().drawings[0];
    assert!(!drawing.is_picture && !drawing.has_text);
    assert_eq!(
        before(&doc, drawing.place.paragraph.unwrap()),
        (1, "\u{F0A8}9\u{1F600}④".into())
    );
}

#[test]
fn test_pictures_are_read_where_they_stand() {
    let _defaults = default_limits();
    let doc = open(parts_sample().build());
    let pictures: Vec<_> = doc
        .parts()
        .drawings
        .iter()
        .filter(|d| d.is_picture)
        .collect();
    // The form field's data is no picture; the hidden one is not shown.
    let seen: Vec<_> = pictures.iter().map(|d| (d.placement, d.shown)).collect();
    assert_eq!(
        seen,
        [
            (Placement::Inline, true),
            (Placement::Inline, false),
            (Placement::Floating, true),
        ]
    );
    for d in &pictures {
        assert_eq!((d.shape_type, d.format), (75, Some(ImageFormat::Png)));
        let picture = doc.picture(d).unwrap();
        assert_eq!((picture.format, &picture.data[..]), (ImageFormat::Png, PNG));
    }
    let floating = pictures[2].place.paragraph.unwrap();
    assert_eq!(before(&doc, floating), (3, "note typed* picture ".into()));
    // The text boxes' frames are drawings that show no picture.
    let frame = doc.parts().drawings.iter().find(|d| d.has_text).unwrap();
    assert!(!frame.is_picture && doc.picture(frame).is_none());
}

/// An embedded object that floats is a picture shape whose text box holds the
/// object's field, with the same picture in it: one picture, not two.
#[test]
fn test_a_floating_objects_picture_counts_once() {
    let _defaults = default_limits();
    for (properties, pictures) in [(&[(0x80, 1), (0x4104, 1)][..], 1), (&[(0x80, 1)], 1)] {
        let mut doc = PartsDoc::default();
        doc.stories[0] = vec![para("\u{8}")];
        doc.stories[5] = vec![para("\u{1}"), para("")];
        doc.runs = vec![
            (2, Vec::new()),
            (1, vec![0x03, 0x6A, 0, 0, 0, 0, 0x0A, 0x08, 1]),
        ];
        doc.data = picf(&art_shape(75, 900, 0x10, &[(0x4104, 1)]), &art_png());
        doc.tables = vec![
            (40, plcf_spa(&[(0, 100)], doc.size(0))),
            (
                50,
                art_content(
                    &[art_fbse(&art_png(), u32::MAX)],
                    &[art_shape(75, 100, 0x10, properties)],
                    &[],
                ),
            ),
            (56, plcf_txbx(&[(2, 100, false)])),
        ];
        let doc = open(doc.build());
        let seen: Vec<_> = doc
            .parts()
            .drawings
            .iter()
            .filter(|d| d.is_picture)
            .collect();
        assert_eq!(seen.len(), pictures, "{properties:?}");
        assert!(seen[0].ole);
        // Where the shape shows none, the one in the box says which box.
        let in_box = (properties.len() == 1).then_some(0);
        assert_eq!(seen[0].place.text_box, in_box);
    }
}

#[test]
fn test_notes_have_their_mark_and_text() {
    let _defaults = default_limits();
    let doc = open(parts_sample().build());
    let notes: Vec<_> = doc
        .parts()
        .notes
        .iter()
        .map(|n| {
            let mark = before(&doc, n.mark.paragraph.unwrap());
            (n.endnote, mark, n.auto, n.custom, texts(&doc, &n.paragraphs))
        })
        .collect();
    let text = |t: &str| vec![t.to_string()];
    assert_eq!(
        notes,
        [
            (false, (3, "note".into()), true, None, text(" first")),
            (false, (3, "note typed".into()), false, Some('*'), text("* second")),
            (true, (0, String::new()), true, None, text(" last")),
        ]
    );
}

/// Each header and footer under the section that states it, whether Word shows
/// it, and its fields apart.
#[test]
fn test_headers_say_which_word_shows() {
    let _defaults = default_limits();
    let headers = |sample: &PartsDoc| {
        let doc = open(sample.build());
        assert_eq!(doc.parts().sections, 2);
        let part = |h: &office_oxide::doc::HeaderPart| {
            (h.section, h.story, h.used, texts(&doc, &h.paragraphs).concat())
        };
        let first = &doc.parts().headers[0];
        assert_eq!(first.fields, [("PAGE".to_string(), "3".to_string())]);
        // The result is where the paragraph's text has it: after "Page ".
        assert_eq!(first.field_places, [Some((first.paragraphs.start, 5))]);
        assert_eq!(results(&doc, &first.fields, &first.field_places), ["3"]);
        doc.parts().headers.iter().map(part).collect::<Vec<_>>()
    };
    let expected = |first: bool, even: bool| {
        [
            (0, 1, true, "Page 3 of it".to_string()),
            (0, 4, first, "First d".to_string()),
            (1, 0, even, "Even".to_string()),
        ]
    };
    let mut sample = parts_sample();
    assert_eq!(headers(&sample), expected(true, false));
    // Dop.fFacingPages.
    sample.tables.push((31, vec![1, 0, 0, 0]));
    assert_eq!(headers(&sample), expected(true, true));
    // No section has a different first page.
    sample.word[0].1[4] = 0;
    assert_eq!(headers(&sample), expected(false, true));
    // The second does, and shows the first's: it states none of its own.
    let main = sample.size(0);
    let split = sample.cp(0, "note");
    let sed = |sepx: u32| [&[0; 2][..], &sepx.to_le_bytes(), &[0; 6]].concat();
    sample.word[0].1[4] = 1;
    sample
        .tables
        .push((6, plc(&[0, split, main], &[sed(u32::MAX), sed(0x3A0)])));
    assert_eq!(headers(&sample), expected(true, true));
}

/// What `to_ir` gives does not depend on the tables `parts` reads alone.
#[test]
fn test_a_word_6_file_has_no_parts_and_keeps_its_text() {
    let _defaults = default_limits();
    let bytes = build_word6_doc(0xA5DC, b"Old text.\r");
    let doc = open(bytes);
    assert!(doc.plain_text().contains("Old text."));
    let parts = doc.parts();
    assert!(parts.text_boxes.is_empty() && parts.drawings.is_empty() && parts.headers.is_empty());
    assert!(doc.story_paragraph_list_info().is_empty());
}

/// A next pseudo-random number (xorshift).
fn next(state: &mut u64) -> usize {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    (*state >> 8) as usize
}

/// Read everything `parts` gives, as a caller would.
fn read_all(bytes: Vec<u8>) {
    let Ok(doc) = DocDocument::from_reader(Cursor::new(bytes)) else {
        return;
    };
    let main = doc.paragraph_list_info();
    let stories = doc.story_paragraph_list_info();
    let parts = doc.parts();
    let place = |p: &office_oxide::doc::Place| {
        if let Some((i, chars)) = p.paragraph {
            assert!(chars <= main[i].text.chars().count());
        }
        assert!(p.text_box.is_none_or(|i| i < parts.text_boxes.len()));
    };
    for b in &parts.text_boxes {
        assert!(b.paragraphs.end <= stories.len());
        b.anchor.iter().for_each(place);
        let _ = doc.story_elements(b.paragraphs.clone());
    }
    for d in &parts.drawings {
        place(&d.place);
        let _ = doc.picture(d);
    }
    for n in &parts.notes {
        place(&n.mark);
        let _ = doc.story_elements(n.paragraphs.clone());
    }
    for h in &parts.headers {
        assert!(h.section < parts.sections);
        assert_eq!(h.field_places.len(), h.fields.len());
        for (paragraph, at) in h.field_places.iter().flatten() {
            assert!(*at <= stories[*paragraph].text.chars().count());
        }
        let _ = doc.story_elements(h.paragraphs.clone());
    }
}

/// Values a damaged length, position or offset is likely to have.
const EXTREMES: [u32; 8] = [
    0,
    1,
    0x7FFF_FFFF,
    0x8000_0000,
    0xFFFF_FFF0,
    0xFFFF_FFFF,
    0xFFFF,
    0x400,
];

/// 2,000 damaged copies of each structure, each with a few bytes or one word
/// changed: no panic, no hang, no place outside the text.
#[test]
fn test_damaged_parts_never_panic() {
    let _defaults = default_limits();
    let sample = parts_sample();
    let tables = sample.tables.len();
    let mut state = 0x9E37_79B9_7F4A_7C15;
    // Each table in turn (positions, shapes), the Data stream, the streams
    // around them.
    for target in 0..tables + 3 {
        for _ in 0..2000 {
            let mut doc = parts_sample();
            let mut damage = |bytes: &mut [u8]| {
                let at = next(&mut state) % bytes.len();
                if next(&mut state).is_multiple_of(2) && bytes.len() >= 4 {
                    let at = at.min(bytes.len() - 4) & !1;
                    let value = EXTREMES[next(&mut state) % EXTREMES.len()];
                    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
                } else {
                    for k in 0..3 {
                        let at = (at + k * 5) % bytes.len();
                        bytes[at] = next(&mut state) as u8;
                    }
                }
            };
            if target < tables {
                damage(&mut doc.tables[target].1);
            } else if target == tables {
                damage(&mut doc.data);
            }
            let [mut word, mut table, data] = doc.streams();
            if target == tables + 1 {
                damage(&mut word[0x4C..0x400]);
            } else if target == tables + 2 {
                damage(&mut table);
            }
            read_all(cfb_with_streams(&[
                ("WordDocument", &word),
                ("0Table", &table),
                ("Data", &data),
            ]));
        }
    }
}

/// Groups nested past any real drawing: read to a bound, not to the bottom of
/// the stack.
#[test]
fn test_deeply_nested_groups_do_not_overflow_the_stack() {
    let _defaults = default_limits();
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}text")];
    let mut group = art_shape(202, 5, 0, &[(0x80, 1)]);
    for _ in 0..2000 {
        group = art(0xF, 0xF003, &group);
    }
    doc.tables = vec![
        (40, plcf_spa(&[(0, 5)], doc.size(0))),
        (50, art_content(&[], &[group], &[])),
    ];
    read_all(doc.build());
}

/// A shape anchored by itself, and by its own group: each is drawn once.
#[test]
fn test_shapes_that_repeat_an_id_are_bounded() {
    let _defaults = default_limits();
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}\u{8}")];
    let anchors: Vec<(u32, u32)> = (0..8).map(|cp| (cp, 7)).collect();
    doc.tables = vec![
        (40, plcf_spa(&anchors, doc.size(0))),
        (50, art_content(&[], &[art_group(7, &[art_shape(1, 7, 0, &[])])], &[])),
    ];
    let doc = open(doc.build());
    assert_eq!(doc.parts().drawings.len(), 1);
}

/// Headers the list of stories runs out of, and more sections than it has.
#[test]
fn test_more_sections_than_header_stories() {
    let _defaults = default_limits();
    let mut doc = parts_sample();
    let sections = 5000u32;
    let cps: Vec<u32> = (0..=sections).map(|i| i.min(doc.size(0))).collect();
    doc.tables
        .push((6, plc(&cps, &vec![vec![0; 12]; sections as usize])));
    let doc = open(doc.build());
    assert_eq!(doc.parts().sections, 5000);
    assert_eq!(doc.parts().headers.len(), 3);
}

/// Many characters that name overlapping pictures, and many pieces of one
/// paragraph with an anchor on each character, cost about the size of the file.
#[test]
fn test_parts_that_repeat_are_not_read_over_and_over() {
    let _defaults = default_limits();
    let time = |n: usize| {
        let text: &'static str = Box::leak("\u{8}".repeat(n).into_boxed_str());
        let mut doc = PartsDoc::default();
        doc.stories[0] = vec![para(text)];
        let anchors: Vec<(u32, u32)> = (0..n as u32).map(|cp| (cp, cp + 2)).collect();
        let shapes: Vec<Vec<u8>> = anchors
            .iter()
            .map(|a| art_shape(75, a.1, 0, &[(0x4104, 1)]))
            .collect();
        let picture = art(0x6E00, 0xF01E, &vec![1; 100 * n]);
        doc.tables = vec![
            (40, plcf_spa(&anchors, n as u32 + 1)),
            (50, art_content(&[art_fbse(&picture, u32::MAX)], &shapes, &[])),
        ];
        let bytes = doc.build();
        let start = std::time::Instant::now();
        let doc = open(bytes);
        assert_eq!(doc.parts().drawings.len(), n);
        start.elapsed()
    };
    let small = time(2000).max(std::time::Duration::from_millis(5));
    let large = time(16000);
    assert!(large < small * 40, "8 times the input took {small:?}, then {large:?}");
}

/// A text box anchored at a hidden character, or a note whose mark is hidden,
/// is not shown: Word prints neither, and gives the note no number.
#[test]
fn test_a_hidden_anchor_or_mark_is_not_shown() {
    let _defaults = default_limits();
    let shown = |sample: &PartsDoc| {
        let doc = open(sample.build());
        let parts = doc.parts();
        (
            parts.text_boxes.iter().map(|b| b.shown).collect::<Vec<_>>(),
            parts.notes.iter().map(|n| n.shown).collect::<Vec<_>>(),
        )
    };
    let mut sample = parts_sample();
    assert_eq!(shown(&sample), (vec![true, true, true], vec![true, true, true]));
    // sprmCFVanish on the first box's anchor and the first note's mark.
    let anchor = sample.cp(0, "\u{8}a") as usize;
    let mark = sample.cp(0, "\u{2}") as usize;
    let vanish = || vec![0x3C, 0x08, 1];
    sample.runs.extend([
        (anchor - 3, Vec::new()),
        (1, vanish()),
        (mark - anchor - 1, Vec::new()),
        (1, vanish()),
    ]);
    assert_eq!(shown(&sample), (vec![false, true, true], vec![false, true, true]));
}

/// A file cut short anywhere in its stories: each field has its place, and the
/// text at a place is the field's result, however much of either is left.
#[test]
fn test_fields_and_their_places_agree_in_a_cut_file() {
    let _defaults = default_limits();
    let [word, table, data] = parts_sample().streams();
    let utf16 = |t: &str| {
        t.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<u8>>()
    };
    let find = |t: &str| {
        let t = utf16(t);
        word.windows(t.len())
            .position(|w| w == t)
            .expect("the text is there")
    };
    let mut checked = 0;
    for len in find("Page ")..word.len() {
        let bytes = cfb_with_streams(&[
            ("WordDocument", &word[..len]),
            ("0Table", &table),
            ("Data", &data),
        ]);
        let Ok(doc) = DocDocument::from_reader(Cursor::new(bytes)) else {
            continue;
        };
        let stories = doc.story_paragraph_list_info();
        let parts = doc.parts();
        let all = parts
            .headers
            .iter()
            .map(|h| (&h.fields, &h.field_places))
            .chain(
                parts
                    .text_boxes
                    .iter()
                    .map(|b| (&b.fields, &b.field_places)),
            );
        for (fields, places) in all {
            assert_eq!(fields.len(), places.len(), "cut at {len}");
            for ((_, result), place) in fields.iter().zip(places) {
                let Some((paragraph, at)) = place else {
                    continue;
                };
                let text: String = stories[*paragraph]
                    .text
                    .chars()
                    .skip(*at)
                    .take(result.chars().count())
                    .collect();
                assert_eq!(&text, result, "cut at {len}");
                checked += 1;
            }
        }
    }
    assert!(checked > 0);
}

/// A character enclosed with Word's "Enclose Characters" (an `EQ` field with no
/// result) reads as ① in every reader; round another frame, as the character.
#[test]
fn test_enclosed_characters_are_read() {
    let _defaults = default_limits();
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para(
        "\u{13} EQ \\o\\ac(○,1)\u{15} first \u{13}eq \\o\\ac(□,\\s\\up1(B))\u{15} seal",
    )];
    let doc = open(doc.build());
    assert_eq!(doc.paragraph_list_info()[0].text, "① first B seal");
    assert!(doc.plain_text().contains("① first B seal"));
    let ir = office_oxide::Document::from_reader(
        Cursor::new(parts_sample().build()),
        office_oxide::DocumentFormat::Doc,
    );
    assert!(ir.is_ok());
}

/// A section set to a different first page that states no header of its own
/// shows the first-page header of the section before, even where the list of
/// header stories ends before it.
#[test]
fn test_a_later_section_shows_the_first_page_header_it_inherits() {
    let _defaults = default_limits();
    let used = |title_page: u8| {
        let mut doc = PartsDoc::default();
        doc.stories[0] = vec![para("one"), para("two")];
        doc.stories[2] = vec![para("First"), para(""), para("")];
        let sed = |sepx: u32| [&[0; 2][..], &sepx.to_le_bytes(), &[0; 6]].concat();
        let split = doc.cp(0, "two");
        // Six separators, then the first section's stories: only the
        // first-page header has text.
        let mut hdd = vec![0; 11];
        hdd.extend([7, 7, 8]);
        doc.tables = vec![
            (6, plc(&[0, split, doc.size(0)], &[sed(u32::MAX), sed(0x3A0)])),
            (11, plc(&hdd, &[])),
        ];
        doc.word = vec![(0x3A0, vec![3, 0, 0x0A, 0x30, title_page])];
        let doc = open(doc.build());
        assert_eq!(doc.parts().sections, 2);
        let headers = &doc.parts().headers;
        assert_eq!(headers.len(), 1);
        assert_eq!((headers[0].section, headers[0].story), (0, 4));
        assert_eq!(texts(&doc, &headers[0].paragraphs), ["First"]);
        headers[0].used
    };
    assert!(used(1));
    assert!(!used(0));
}

/// Header and note stories whose bounds run past their story's length are
/// left out, not read from the stories after them.
#[test]
fn test_story_bounds_past_their_story_are_left_out() {
    let _defaults = default_limits();
    let sample = parts_sample();
    let [mut word, table, data] = sample.streams();
    // ccpFtn, ccpHdd, ccpEdn: shorter than what PlcffndTxt, PlcfHdd and
    // PlcfendTxt name.
    for at in [0x50, 0x54, 0x60] {
        word[at..at + 4].copy_from_slice(&2u32.to_le_bytes());
    }
    let doc = open(cfb_with_streams(&[
        ("WordDocument", &word),
        ("0Table", &table),
        ("Data", &data),
    ]));
    assert!(doc.parts().headers.is_empty());
    assert!(doc.parts().notes.is_empty());
    assert!(!doc.parts().text_boxes.is_empty());
    // A footnote whose mark is past the main text is left out; the other
    // notes stay.
    let mut sample = parts_sample();
    let past = sample.size(0) + 5;
    let marks = [sample.cp(0, "\u{2}"), past, sample.size(0)];
    sample.tables[0].1 = plc(&marks, &[vec![1, 0], vec![0, 0]]);
    let doc = open(sample.build());
    let notes: Vec<_> = doc
        .parts()
        .notes
        .iter()
        .map(|n| (n.endnote, n.auto))
        .collect();
    assert_eq!(notes, [(false, true), (true, true)]);
}

/// A store entry or a shape record too short for its fixed fields is no
/// picture and no shape: the bytes after it are not read as its own.
#[test]
fn test_records_too_short_for_their_fields_are_none() {
    let _defaults = default_limits();
    let read = |store: Vec<Vec<u8>>, shape: Vec<u8>| {
        let mut doc = PartsDoc::default();
        doc.stories[0] = vec![para("\u{8}")];
        doc.tables = vec![
            (40, plcf_spa(&[(0, 100)], doc.size(0))),
            (50, art_content(&store, &[shape], &[])),
        ];
        open(doc.build())
    };
    let picture = art_shape(75, 100, 0, &[(0x4104, 1)]);
    let doc = read(vec![art(0x62, 0xF007, &[]), art_fbse(&art_png(), u32::MAX)], picture);
    let drawing = &doc.parts().drawings[0];
    assert!(drawing.is_picture);
    assert_eq!(drawing.format, None);
    assert!(doc.picture(drawing).is_none());
    // An FSP of four bytes: its shape has no id, so nothing is anchored.
    let fsp = art(75 << 4 | 2, 0xF00A, &100u32.to_le_bytes());
    let fopt = art(1 << 4 | 3, 0xF00B, &[0x04, 0x41, 1, 0, 0, 0]);
    let shape = art(0xF, 0xF004, &[fsp, fopt].concat());
    let doc = read(vec![art_fbse(&art_png(), u32::MAX)], shape);
    assert!(doc.parts().drawings.is_empty());
}

/// An EMF BLIP record whose metafile is \`size\` zero bytes, compressed.
fn compressed_emf(size: usize) -> Vec<u8> {
    use std::io::Write;
    let mut zlib = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    zlib.write_all(&vec![0; size]).unwrap();
    let packed = zlib.finish().unwrap();
    // OfficeArtMetafileHeader: cbSize, rcBounds, ptSize, cbSave, compression
    // (deflate), filter.
    let mut header = (size as u32).to_le_bytes().to_vec();
    header.extend_from_slice(&[0; 24]);
    header.extend_from_slice(&(packed.len() as u32).to_le_bytes());
    header.extend_from_slice(&[0x00, 0xFE]);
    art(0x3D40, 0xF01A, &[&[0; 16][..], &header, &packed].concat())
}

/// Two shapes that show the same compressed metafile: what they inflate to
/// comes out of one allowance for the document, so the second no longer fits.
#[test]
fn test_pictures_share_one_allowance_to_inflate() {
    let mut limits = LimitScope::new();
    let mega = 1 << 20;
    // A quarter of the memory is the allowance: one and a half pictures.
    limits.set(
        office_oxide::limits::max_memory_bytes,
        office_oxide::limits::set_max_memory_bytes,
        6 * mega,
    );
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}\u{8}")];
    doc.tables = vec![
        (40, plcf_spa(&[(0, 100), (1, 101)], doc.size(0))),
        (
            50,
            art_content(
                &[art_fbse(&compressed_emf(mega as usize), u32::MAX)],
                &[
                    art_shape(75, 100, 0, &[(0x4104, 1)]),
                    art_shape(75, 101, 0, &[(0x4104, 1)]),
                ],
                &[],
            ),
        ),
    ];
    let doc = open(doc.build());
    let drawings = &doc.parts().drawings;
    assert_eq!(drawings.len(), 2);
    let first = doc.picture(&drawings[0]).unwrap();
    assert_eq!((first.format, first.data.len()), (ImageFormat::Emf, mega as usize));
    assert!(doc.picture(&drawings[1]).is_none());
    assert!(doc.picture(&drawings[0]).is_none());
}

/// A floating picture is copied out of its stream only up to the picture bytes
/// a document may hold: past them it has no bytes.
#[test]
fn test_a_kept_picture_is_held_to_the_image_limit() {
    let mut limits = LimitScope::new();
    let picture = art(0x6E00, 0xF01E, &[&[0; 17], PNG, &vec![0; 300_000]].concat());
    let read = |doc: &PartsDoc| open(doc.build());
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}")];
    doc.tables = vec![
        (40, plcf_spa(&[(0, 100)], doc.size(0))),
        (
            50,
            art_content(
                &[art_fbse(&picture, u32::MAX)],
                &[art_shape(75, 100, 0, &[(0x4104, 1)])],
                &[],
            ),
        ),
    ];
    assert!(read(&doc).parts().drawings[0].format.is_some());
    // Half the memory is the picture bytes: 200,000, under the 300,000 here.
    limits.set(
        office_oxide::limits::max_memory_bytes,
        office_oxide::limits::set_max_memory_bytes,
        400_000,
    );
    let doc = read(&doc);
    let drawing = &doc.parts().drawings[0];
    assert!(drawing.is_picture);
    assert_eq!(drawing.format, None);
    assert!(doc.picture(drawing).is_none());
}

/// A shape's OfficeArtFOPT with fixed properties, then the complex values in
/// their order.
fn shape_with(shape_type: u16, spid: u32, properties: &[(u16, u32)], complex: &[u8]) -> Vec<u8> {
    let fsp = art(shape_type << 4 | 2, 0xF00A, &[spid.to_le_bytes(), [0; 4]].concat());
    let mut fopt: Vec<u8> = properties
        .iter()
        .flat_map(|(id, op)| id.to_le_bytes().into_iter().chain(op.to_le_bytes()))
        .collect();
    fopt.extend_from_slice(complex);
    let fopt = art((properties.len() as u16) << 4 | 3, 0xF00B, &fopt);
    art(0xF, 0xF004, &[fsp, fopt].concat())
}

fn utf16z(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// The words of WordArt (gtextUNICODE), and a picture named by its file
/// (pibName), not stored.
#[test]
fn test_word_art_and_a_linked_picture_are_read() {
    let _defaults = default_limits();
    let words = utf16z("Draft");
    let name = utf16z("logo.png");
    let mut doc = PartsDoc::default();
    doc.stories[0] = vec![para("\u{8}\u{8}")];
    doc.tables = vec![
        (40, plcf_spa(&[(0, 100), (1, 101)], doc.size(0))),
        (
            50,
            art_content(
                &[],
                &[
                    shape_with(136, 100, &[(0x80C0, words.len() as u32)], &words),
                    shape_with(75, 101, &[(0x8105, name.len() as u32)], &name),
                ],
                &[],
            ),
        ),
    ];
    let doc = open(doc.build());
    let drawings = &doc.parts().drawings;
    assert_eq!(drawings[0].word_art.as_deref(), Some("Draft"));
    assert!(!drawings[0].is_picture);
    assert!(drawings[1].is_picture);
    assert_eq!(drawings[1].format, None);
    assert!(doc.picture(&drawings[1]).is_none());
}

/// An inline picture whose PICF names a linked file first (MM_SHAPEFILE), and
/// one that is a bare metafile after its PICF, as Word 6 wrote them.
#[test]
fn test_inline_pictures_of_the_older_kinds_are_read() {
    let _defaults = default_limits();
    let read = |data: Vec<u8>| {
        let mut doc = PartsDoc::default();
        doc.stories[0] = vec![para("\u{1}")];
        doc.runs = vec![(1, vec![0x03, 0x6A, 0, 0, 0, 0])];
        doc.data = data;
        let doc = open(doc.build());
        let drawing = doc.parts().drawings[0].clone();
        (drawing.format, doc.picture(&drawing).map(|p| p.data))
    };
    // MM_SHAPEFILE: a length byte and the file's name before the shape.
    let mut file = picf(&[], &[]);
    file[6..8].copy_from_slice(&0x66u16.to_le_bytes());
    file.extend_from_slice(&[4, b'a', b'.', b'p', b'g']);
    file.extend(art_shape(75, 900, 0, &[(0x4104, 1)]));
    file.extend(art_fbse(&art_png(), u32::MAX));
    let lcb = file.len() as u32;
    file[..4].copy_from_slice(&lcb.to_le_bytes());
    assert_eq!(read(file), (Some(ImageFormat::Png), Some(PNG.to_vec())));
    // A PICF of mm 8 (MM_ANISOTROPIC) and a WMF of nine words.
    let mut wmf = vec![1, 0, 9, 0, 0, 3, 9, 0, 0, 0];
    wmf.resize(18, 0);
    let mut bare = picf(&[], &[]);
    bare[6..8].copy_from_slice(&8u16.to_le_bytes());
    bare.extend_from_slice(&wmf);
    let lcb = bare.len() as u32;
    bare[..4].copy_from_slice(&lcb.to_le_bytes());
    assert_eq!(read(bare), (Some(ImageFormat::Wmf), Some(wmf)));
}
