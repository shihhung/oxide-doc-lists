#![no_main]

// What a `.doc` holds beside its main text (text boxes, pictures, notes, headers)
// is named by position tables and drawing records that whole-file fuzzing rarely
// reaches behind a valid CFB container, FIB and piece table. This target builds a
// well-formed file with each of them in code and lets the fuzzer overwrite bytes of
// the one it picks, then reads every part. None may panic, overflow or hang.
#[path = "../../tests/common/mod.rs"]
mod common;

use std::io::Cursor;

use common::{cfb_with_streams, parts_sample};
use libfuzzer_sys::fuzz_target;
use office_oxide::doc::DocDocument;

fuzz_target!(|data: &[u8]| {
    // byte 0: which table, the Data stream or the FIB; the rest: patches of an
    // offset (2 bytes) and 4 bytes to write there.
    let [target, patches @ ..] = data else {
        return;
    };
    let mut doc = parts_sample();
    let tables = doc.tables.len();
    let target = usize::from(*target) % (tables + 2);
    let patch = |bytes: &mut [u8]| {
        for p in patches.chunks_exact(6) {
            let at = usize::from(u16::from_le_bytes([p[0], p[1]])) % bytes.len();
            for (to, from) in bytes[at..].iter_mut().zip(&p[2..]) {
                *to = *from;
            }
        }
    };
    if target < tables {
        patch(&mut doc.tables[target].1);
    } else if target == tables {
        patch(&mut doc.data);
    }
    let [mut word, table, data] = doc.streams();
    if target == tables + 1 {
        patch(&mut word[0x4C..0x400]);
    }
    let streams: [(&str, &[u8]); 3] =
        [("WordDocument", &word), ("0Table", &table), ("Data", &data)];
    let Ok(doc) = DocDocument::from_reader(Cursor::new(cfb_with_streams(&streams))) else {
        return;
    };
    let parts = doc.parts();
    for b in &parts.text_boxes {
        let _ = doc.story_elements(b.paragraphs.clone());
    }
    for n in &parts.notes {
        let _ = doc.story_elements(n.paragraphs.clone());
    }
    for h in &parts.headers {
        let _ = doc.story_elements(h.paragraphs.clone());
    }
    for d in &parts.drawings {
        let _ = doc.picture(d);
    }
    let _ = doc.story_paragraph_list_info();
});
