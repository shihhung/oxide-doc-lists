//! A `.doc` whose formatting pages the reader skipped says so through
//! `DocDocument::character_pages_unread()` and `paragraph_pages_unread()`,
//! instead of reading that text as plain. Built in code.

mod common;

use std::io::Cursor;

use common::{
    FibTweaks, Para, Subdocs, build_doc_full, build_doc_streams, cfb_with_streams, prose_grpprl,
};
use office_oxide::doc::{DocDocument, UnreadFkpPages};

/// The builder's first FKP page: the FIB takes pages 0 and 1, then one
/// PapxFkp per paragraph, then the ChpxFkp pages.
const FIRST_FKP_PAGE: usize = 2;

fn paras() -> Vec<Para> {
    paras_of(&["one", "two"])
}

fn paras_of(texts: &[&'static str]) -> Vec<Para> {
    texts
        .iter()
        .map(|&text| Para {
            text,
            terminator: '\r',
            grpprl: prose_grpprl(),
        })
        .collect()
}

fn bold_runs(runs: usize) -> FibTweaks {
    FibTweaks {
        chpx_runs: runs,
        chpx_grpprl: vec![0x35, 0x08, 0x01], // sprmCFBold
        ..Default::default()
    }
}

fn open(bytes: Vec<u8>) -> DocDocument {
    DocDocument::from_reader(Cursor::new(bytes)).expect("synthetic .doc must parse")
}

/// Open the document after setting the run count (byte 511) of FKP `page`.
fn open_with_run_count(page: usize, count: u8) -> DocDocument {
    let (mut word_doc, table) = build_doc_streams(&paras(), &Subdocs::default(), bold_runs(3));
    word_doc[page * 512 + 511] = count;
    open(cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]))
}

#[test]
fn test_doc_with_every_page_read_reports_nothing_unread() {
    let doc = open(build_doc_full(&paras(), &Subdocs::default(), bold_runs(3)));
    assert!(doc.character_pages_unread().all_read());
    assert!(doc.paragraph_pages_unread().all_read());
}

#[test]
fn test_doc_character_page_over_the_spec_limit_is_counted() {
    let chpx_page = FIRST_FKP_PAGE + paras().len();
    // 0x65 is the most [MS-DOC] ChpxFkp allows; the builder's page holds 3
    // runs, so a larger count only changes whether the page is read.
    let doc = open_with_run_count(chpx_page, 0x66);
    assert_eq!(
        doc.character_pages_unread(),
        UnreadFkpPages {
            pages: 1,
            ..Default::default()
        }
    );
    assert!(doc.paragraph_pages_unread().all_read());
    assert!(doc.plain_text().contains("one"), "the text is still read");
}

#[test]
fn test_doc_paragraph_page_over_the_spec_limit_is_counted() {
    let doc = open_with_run_count(FIRST_FKP_PAGE + 1, 0x1E);
    assert_eq!(
        doc.paragraph_pages_unread(),
        UnreadFkpPages {
            pages: 1,
            ..Default::default()
        }
    );
    assert!(doc.character_pages_unread().all_read());
}

#[test]
fn test_doc_character_index_outside_the_table_stream_is_reported() {
    let (mut word_doc, table) = build_doc_streams(&paras(), &Subdocs::default(), bold_runs(3));
    // fcPlcfBteChpx (0x00FA) past the end of the table stream.
    word_doc[0x00FA..0x00FE].copy_from_slice(&(table.len() as u32 + 64).to_le_bytes());
    let doc = open(cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]));
    assert_eq!(
        doc.character_pages_unread(),
        UnreadFkpPages {
            index_damaged: true,
            ..Default::default()
        }
    );
}

/// Pieces piled on the same bytes make the reader set every page it read
/// aside, character and paragraph formatting both; it already warns, and
/// now says so here too. Enough runs and paragraphs that mapping them to
/// 800 pieces is over the reader's work limit.
#[test]
fn test_doc_formatting_set_aside_for_piled_pieces_is_reported() {
    let tweaks = FibTweaks {
        piled_pieces: 800,
        ..bold_runs(60)
    };
    let doc = open(build_doc_full(&paras_of(&["one"; 20]), &Subdocs::default(), tweaks));
    assert!(doc.character_pages_unread().set_aside);
    assert!(doc.paragraph_pages_unread().set_aside);
    assert_eq!(doc.character_pages_unread().pages, 0);
}

/// A Word 6.0/95 file: its reader does not read character formatting, so
/// it says the formatting was not read rather than all read.
#[test]
fn test_doc_word6_character_formatting_is_reported_not_read() {
    let doc = open(common::build_word6_doc(0xA5DC, b"Hello from Word 6.\r"));
    assert_eq!(
        doc.character_pages_unread(),
        UnreadFkpPages {
            not_read: true,
            ..Default::default()
        }
    );
}

/// A header that gives the PlcBteChpx a size but places it at offset 0:
/// the index is not read, and that is said, not reported as all read.
#[test]
fn test_doc_character_index_at_offset_zero_is_reported_not_read() {
    let (mut word_doc, table) = build_doc_streams(&paras(), &Subdocs::default(), bold_runs(3));
    word_doc[0x00FA..0x00FE].copy_from_slice(&0u32.to_le_bytes());
    let doc = open(cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]));
    assert!(doc.character_pages_unread().not_read);
    assert!(!doc.character_pages_unread().all_read());
    assert!(doc.plain_text().contains("one"), "the text is still read");
}

/// An index offset at the top of the 32-bit range: no overflow, the
/// index is reported damaged.
#[test]
fn test_doc_character_index_at_the_top_of_the_range_is_reported_damaged() {
    let (mut word_doc, table) = build_doc_streams(&paras(), &Subdocs::default(), bold_runs(3));
    word_doc[0x00FA..0x00FE].copy_from_slice(&u32::MAX.to_le_bytes());
    let doc = open(cfb_with_streams(&[("WordDocument", &word_doc), ("0Table", &table)]));
    assert!(doc.character_pages_unread().index_damaged);
}
