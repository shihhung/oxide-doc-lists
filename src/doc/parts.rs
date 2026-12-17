//! What a `.doc` holds beside the words of its main text: text boxes, pictures
//! and drawn shapes, notes, and headers and footers, each with the place it
//! belongs to.
//!
//! Word 97 and later only. Every offset is checked against the stream it
//! points into, and what cannot be followed is left out or given as `None`. The
//! work is held to the size of the streams: structures that name the same
//! bytes over and over are read once, or not past a budget.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use super::chpx::resolve_excluded_cp_ranges;
use super::document::plc_layout;
use super::fib::Fib;
use super::fonts::SymbolRuns;
use super::images::{DocImage, ImageFormat, picf_picture_at};
use super::papx::DocParagraph;
use super::piece_table::{
    MAX_ENCLOSED_INSTRUCTION, Piece, decode_cp_range_symbols, enclosed_character,
    piece_backed_cp_end,
};
use super::sprm::ChpProps;
use crate::cfb::blip::{BlipDiagnostics, extract_one_blip};
use crate::limits::InflateBudget;

/// A place in the text.
///
/// One of `paragraph`, `header_story` and `text_box` says where; none does for a
/// place in a note or a comment, or one no paragraph or story holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// In the header document, not the main text.
    pub header: bool,
    /// The character position: in the header document, counted from its start;
    /// elsewhere, counted over every story, the main text first.
    pub cp: u32,
    /// In the main text: the paragraph, by its index in
    /// [`DocDocument::paragraph_list_info`](super::DocDocument::paragraph_list_info),
    /// and how many characters of its text come before the place.
    pub paragraph: Option<(usize, usize)>,
    /// In the header document: the section, from 0, and the story (see
    /// [`HeaderPart::story`]).
    pub header_story: Option<(usize, usize)>,
    /// In a text box: which, by index in [`DocParts::text_boxes`].
    pub text_box: Option<usize>,
}

/// One text box.
#[derive(Debug, Clone)]
pub struct TextBoxPart {
    /// Where its shape is anchored, or the outermost group that holds it.
    /// `None` when the file has no anchor for it.
    pub anchor: Option<Place>,
    /// The character it is anchored at is one Word shows, as
    /// [`DrawingPart::shown`]; `true` when it has no anchor: nothing hides it.
    pub shown: bool,
    /// It belongs to a header or footer.
    pub header: bool,
    /// Its paragraphs, by index in
    /// [`DocDocument::story_paragraph_list_info`](super::DocDocument::story_paragraph_list_info).
    pub paragraphs: Range<usize>,
    /// Its fields: the instruction, a field's in its instruction written in
    /// it (`= PAGE - 1`), and the result stored in the file (for a `PAGE`
    /// field, the number at the last save), as many characters as its
    /// paragraph's text has for it.
    pub fields: Vec<(String, String)>,
    /// Where each of `fields`' results starts: the paragraph, by its index in
    /// [`DocDocument::story_paragraph_list_info`](super::DocDocument::story_paragraph_list_info),
    /// and how many characters of its text come before the result. `None` for
    /// a field with no result. Read in the same pass as `fields`: one for each.
    pub field_places: Vec<Option<(usize, usize)>>,
}

/// How a picture or shape sits in the text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// It stands in the line like a character.
    Inline,
    /// It is anchored to a character and placed by its own position.
    Floating,
}

/// One picture or drawn shape.
#[derive(Debug, Clone)]
pub struct DrawingPart {
    /// Where it is.
    pub place: Place,
    /// Inline or floating.
    pub placement: Placement,
    /// The shape type, an `MSOSPT` ([MS-ODRAW] §2.4.24; 75 is a picture frame,
    /// 202 a text box).
    pub shape_type: u16,
    /// It shows a picture, not only a drawn shape.
    pub is_picture: bool,
    /// The picture's format; `None` for a shape that shows none, and for a
    /// picture whose data is not in the file.
    pub format: Option<ImageFormat>,
    /// The picture stands for an embedded object.
    pub ole: bool,
    /// Its character is one Word shows: in no field's instruction, not hidden
    /// and not deleted.
    pub shown: bool,
    /// The shape holds a text box, which is in [`DocParts::text_boxes`].
    pub has_text: bool,
    /// The words a WordArt shape draws.
    pub word_art: Option<String>,
    blip: Option<Blip>,
}

/// Where a picture's bytes are.
#[derive(Debug, Clone)]
enum Blip {
    /// An OfficeArt BLIP record in the Data stream, with its header.
    Data(Range<usize>),
    /// A `PICF` followed by its metafile or bitmap, in the Data stream.
    Picf(usize),
    /// A BLIP record of the document's store, copied: the streams it is in are
    /// not kept.
    Kept(Arc<[u8]>),
}

/// One footnote or endnote.
#[derive(Debug, Clone)]
pub struct NotePart {
    /// An endnote.
    pub endnote: bool,
    /// Where its mark is in the main text.
    pub mark: Place,
    /// Its mark is a character Word shows, as [`DrawingPart::shown`]: a note
    /// whose mark is hidden is not printed, and Word gives it no number.
    pub shown: bool,
    /// Word numbers it; otherwise its mark is `custom`.
    pub auto: bool,
    /// The mark the author typed.
    pub custom: Option<char>,
    /// Its paragraphs, by index in
    /// [`DocDocument::story_paragraph_list_info`](super::DocDocument::story_paragraph_list_info).
    pub paragraphs: Range<usize>,
}

/// One header or footer, under the section that states it. A section that
/// states none shows the one of the section before.
#[derive(Debug, Clone)]
pub struct HeaderPart {
    /// The section, from 0.
    pub section: usize,
    /// 0 even header, 1 odd header, 2 even footer, 3 odd footer, 4 first
    /// header, 5 first footer ([MS-DOC] §2.3.3).
    pub story: usize,
    /// Word shows it: the even ones only when the document has different even
    /// pages, the first-page ones only when a section that shows this one has a
    /// different first page.
    pub used: bool,
    /// Its paragraphs, by index in
    /// [`DocDocument::story_paragraph_list_info`](super::DocDocument::story_paragraph_list_info).
    pub paragraphs: Range<usize>,
    /// Its fields, as in [`TextBoxPart::fields`].
    pub fields: Vec<(String, String)>,
    /// Where their results are, as in [`TextBoxPart::field_places`].
    pub field_places: Vec<Option<(usize, usize)>>,
}

/// What a document holds beside the words of its main text.
#[derive(Debug, Clone, Default)]
pub struct DocParts {
    /// The text boxes: the main text's, then the header document's, each in the
    /// order the file keeps their text.
    pub text_boxes: Vec<TextBoxPart>,
    /// Pictures and shapes, in text order, the header document's last.
    pub drawings: Vec<DrawingPart>,
    /// The footnotes, then the endnotes.
    pub notes: Vec<NotePart>,
    /// The headers and footers, section by section.
    pub headers: Vec<HeaderPart>,
    /// How many sections the document has.
    pub sections: usize,
}

impl DrawingPart {
    /// The picture, decoded. `data` is the document's Data stream; a compressed
    /// metafile takes what it inflates to from `budget`.
    pub(super) fn picture(&self, data: &[u8], budget: &mut InflateBudget) -> Option<DocImage> {
        let record = match self.blip.as_ref()? {
            Blip::Data(at) => data.get(at.clone())?,
            Blip::Picf(at) => return Some(picf_picture_at(data, *at)?.0),
            Blip::Kept(record) => record,
        };
        extract_one_blip(
            record,
            u16_at(record, 2)?,
            u16_at(record, 0)? >> 4,
            RECORD_HEADER,
            record.len(),
            budget,
            &mut BlipDiagnostics::default(),
        )
    }
}

/// What [`read`] reads from.
pub(super) struct Source<'a> {
    pub word: &'a [u8],
    pub table: &'a [u8],
    pub data: &'a [u8],
    pub fib: &'a Fib,
    pub pieces: &'a [Piece],
    /// Every character run, sorted by start.
    pub runs: &'a [(u32, u32, ChpProps)],
    pub symbols: &'a SymbolRuns,
    /// The main text's paragraphs, and those of the stories after it.
    pub main: &'a [DocParagraph],
    pub stories: &'a [DocParagraph],
}

// Positions of pairs in FibRgFcLcb97 ([MS-DOC] §2.5.6).
const PLCFFND_REF: usize = 2;
const PLCFFND_TXT: usize = 3;
const PLCF_SED: usize = 6;
const PLCF_HDD: usize = 11;
const DOP: usize = 31;
const PLC_SPA_MOM: usize = 40;
const PLC_SPA_HDR: usize = 41;
const PLCFEND_REF: usize = 46;
const PLCFEND_TXT: usize = 47;
const DGG_INFO: usize = 50;
const PLCFTXBX_TXT: usize = 56;
const PLCF_HDRTXBX_TXT: usize = 58;

// Record types ([MS-ODRAW] §2.2).
const DGG_CONTAINER: u16 = 0xF000;
const BSTORE_CONTAINER: u16 = 0xF001;
const DG_CONTAINER: u16 = 0xF002;
const SPGR_CONTAINER: u16 = 0xF003;
const SP_CONTAINER: u16 = 0xF004;
const FBSE: u16 = 0xF007;
const FSP: u16 = 0xF00A;
const FOPT: u16 = 0xF00B;
const SECONDARY_FOPT: u16 = 0xF121;
const TERTIARY_FOPT: u16 = 0xF122;

/// The fixed part of an `OfficeArtFBSE` ([MS-ODRAW] §2.2.32) and an
/// `OfficeArtFSP` (§2.2.40).
const FBSE_FIXED: usize = 36;
const FSP_SIZE: usize = 8;
/// Size of an OfficeArt record header ([MS-ODRAW] §2.2.1).
const RECORD_HEADER: usize = 8;
/// `OfficeArtFSP.fGroup` and `fOleShape` ([MS-ODRAW] §2.2.40).
const FSP_GROUP: u32 = 0x1;
const FSP_OLE: u32 = 0x10;

/// The stories after the main text, by their place in the FIB's lengths.
const HEADERS: usize = 2;

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(*b.get(at..)?.first_chunk()?))
}

/// The `i`th fc/lcb pair of `FibRgFcLcb97` ([MS-DOC] §2.5.6).
fn pair(word: &[u8], i: usize) -> (u32, u32) {
    let at = 0x9A + i * 8;
    (u32_at(word, at).unwrap_or(0), u32_at(word, at + 4).unwrap_or(0))
}

/// The CPs of a PLC, one more than its data elements, and where those start.
fn plc(table: &[u8], (fc, lcb): (u32, u32), elem: usize) -> Option<(Vec<u32>, usize)> {
    let (n, data) = plc_layout(table, fc, lcb, elem)?;
    let cps = (0..=n)
        .map(|i| u32_at(table, fc as usize + i * 4))
        .collect::<Option<Vec<u32>>>()?;
    Some((cps, data))
}

/// As [`plc`], for CPs that bound stories: out of order, they bound nothing.
fn bounds(table: &[u8], at: (u32, u32), elem: usize) -> Option<(Vec<u32>, usize)> {
    plc(table, at, elem).filter(|(cps, _)| cps.is_sorted())
}

/// What a position no piece has bytes for reads as: an optional hyphen, which
/// the text leaves out too.
const NO_TEXT: u16 = 0x1F;

/// The text as 16-bit units indexed by CP, an 8-bit byte as the `lid` code
/// page has it (`codepage::decode_byte`, always a character of the BMP): the
/// marks below U+0020 are the same either way.
fn units(word: &[u8], pieces: &[Piece], total: u32, lid: u16) -> Vec<u16> {
    // A character takes at least a byte, whatever the piece table claims.
    let total = total
        .min(pieces.last().map_or(0, |p| p.cp_end))
        .min(u32::try_from(word.len()).unwrap_or(u32::MAX));
    let mut out = vec![NO_TEXT; total as usize];
    for p in pieces {
        let end = piece_backed_cp_end(p, word.len()).min(p.cp_end).min(total);
        for cp in p.cp_start..end {
            let k = (cp - p.cp_start) as usize;
            let unit = if p.is_compressed {
                word.get(((p.fc & !0x4000_0000) / 2) as usize + k)
                    .and_then(|&b| {
                        u16::try_from(u32::from(super::codepage::decode_byte(b, lid))).ok()
                    })
            } else {
                u16_at(word, p.fc as usize + 2 * k)
            };
            if let Some(unit) = unit {
                out[cp as usize] = unit;
            }
        }
    }
    out
}

/// The fields open at a position.
#[derive(Default)]
struct OpenFields {
    /// For each, whether its separator has been passed.
    in_result: Vec<bool>,
    /// The instruction of each, as far as [`enclosed_character`] reads one.
    instructions: Vec<String>,
    /// How many are still in their instruction.
    in_instruction: usize,
}

impl OpenFields {
    /// Take the next unit; for one that closes a field, the characters the
    /// field gives where it is (see [`enclosed_character`]).
    fn step(&mut self, unit: u16) -> Option<String> {
        match unit {
            0x13 => {
                self.in_result.push(false);
                self.instructions.push(String::new());
                self.in_instruction += 1;
            },
            0x14 => {
                if let Some(result @ false) = self.in_result.last_mut() {
                    *result = true;
                    self.in_instruction -= 1;
                }
            },
            0x15 => {
                let instruction = self.instructions.pop().unwrap_or_default();
                if self.in_result.pop() == Some(false) {
                    self.in_instruction -= 1;
                    if self.in_instruction == 0 {
                        return enclosed_character(&instruction);
                    }
                }
            },
            _ => {
                let instruction = self.instructions.last_mut();
                if let (Some(instruction), Some(false)) = (instruction, self.in_result.last()) {
                    if instruction.len() <= 4 * MAX_ENCLOSED_INSTRUCTION {
                        instruction.extend(char::from_u32(u32::from(unit)));
                    }
                }
            },
        }
        None
    }
}

/// For each CP, whether it is in no open field's instruction. `starts` are where
/// the stories start.
fn outside_instructions(units: &[u16], starts: &[u32]) -> Vec<bool> {
    let mut fields = OpenFields::default();
    (0u32..)
        .zip(units)
        .map(|(cp, &unit)| {
            if starts.contains(&cp) {
                fields = OpenFields::default();
            }
            fields.step(unit);
            fields.in_instruction == 0
        })
        .collect()
}

/// For each CP up to the last of `paragraphs` (those of the main text, and
/// those of the stories after it), how many characters of its paragraph's text
/// come before it, as `sanitize_text` leaves the paragraph.
fn offsets_in_paragraphs<'p>(
    units: &[u16],
    paragraphs: impl Iterator<Item = &'p DocParagraph> + Clone,
    is_excluded: impl Fn(u32) -> bool,
) -> Vec<u32> {
    let mut out = Vec::with_capacity(
        paragraphs
            .clone()
            .last()
            .map_or(0, |p| p.cp_end as usize)
            .min(units.len()),
    );
    for p in paragraphs {
        let mut fields = OpenFields::default();
        let mut count = 0;
        let mut after_high = false;
        while out.len() < (p.cp_end as usize).min(units.len()) {
            let cp = out.len();
            out.push(count);
            if is_excluded(cp as u32) {
                continue;
            }
            let unit = units[cp];
            count += fields.step(unit).map_or(0, |t| t.chars().count()) as u32;
            let low = after_high && (0xDC00..0xE000).contains(&unit);
            after_high = (0xD800..0xDC00).contains(&unit);
            let mark = matches!(unit, 0x01 | 0x02 | 0x05 | 0x08 | 0x13..=0x15 | 0x1F);
            if fields.in_instruction == 0 && !mark && !low {
                count += 1;
            }
        }
    }
    out
}

/// One OfficeArt record ([MS-ODRAW] §2.2.1).
#[derive(Clone, Copy)]
struct Record {
    instance: u16,
    ty: u16,
    /// Where its body starts and ends, the end clipped to what holds it.
    body: usize,
    end: usize,
}

/// The records in `b[at..end]`, up to the first that is none.
fn records(b: &[u8], mut at: usize, end: usize) -> impl Iterator<Item = Record> {
    let end = end.min(b.len());
    std::iter::from_fn(move || {
        if at.checked_add(RECORD_HEADER)? > end {
            return None;
        }
        let ty = u16_at(b, at + 2)?;
        if ty < 0xF000 {
            return None;
        }
        let body = at + RECORD_HEADER;
        let record = Record {
            instance: u16_at(b, at)? >> 4,
            ty,
            body,
            end: body.checked_add(u32_at(b, at + 4)? as usize)?.min(end),
        };
        at = record.end;
        Some(record)
    })
}

/// A picture's BLIP record: its format, whether it is in the delay stream, and
/// its bytes there or in the stream that names it.
#[derive(Clone)]
struct BlipAt {
    format: ImageFormat,
    delayed: bool,
    bytes: Range<usize>,
}

/// The picture an FBSE or a bare BLIP record holds. `delay` is the stream an
/// FBSE's `foDelay` points into.
fn blip_of(b: &[u8], r: Record, delay: &[u8]) -> Option<BlipAt> {
    let blip = |stream: &[u8], at: usize, end: usize, delayed| {
        let r = records(stream, at, end).next()?;
        let format = ImageFormat::from_record_type(r.ty);
        format.is_image().then_some(BlipAt {
            format,
            delayed,
            bytes: at..r.end,
        })
    };
    if r.ty != FBSE {
        return blip(b, r.body - RECORD_HEADER, r.end, false);
    }
    // OfficeArtFBSE ([MS-ODRAW] §2.2.32): the picture follows the 36 fixed
    // bytes and the name, or is in the delay stream.
    if r.end - r.body < FBSE_FIXED {
        return None;
    }
    let inside = r.body + 36 + usize::from(*b.get(r.body + 33)?);
    if inside + RECORD_HEADER <= r.end {
        return blip(b, inside, r.end, false);
    }
    let at = u32_at(b, r.body + 28).filter(|&at| at != u32::MAX)?;
    blip(delay, at as usize, delay.len(), true)
}

/// What is kept of an OfficeArtSpContainer ([MS-ODRAW] §2.2.14).
#[derive(Default)]
struct Shape {
    spid: u32,
    shape_type: u16,
    flags: u32,
    /// The picture shown, 1-based in the store.
    pib: Option<u32>,
    /// The picture is named, not stored.
    linked: bool,
    has_text: bool,
    word_art: Option<String>,
}

impl Shape {
    fn is_picture(&self) -> bool {
        self.pib.is_some() || self.linked
    }
}

fn shape(b: &[u8], container: Record) -> Shape {
    let mut s = Shape::default();
    for r in records(b, container.body, container.end) {
        match r.ty {
            FSP if r.end - r.body >= FSP_SIZE => {
                s.shape_type = r.instance;
                s.spid = u32_at(b, r.body).unwrap_or(0);
                s.flags = u32_at(b, r.body + 4).unwrap_or(0);
            },
            FOPT | SECONDARY_FOPT | TERTIARY_FOPT => properties(b, r, &mut s),
            _ => {},
        }
    }
    s
}

/// Read the properties wanted of an OfficeArtFOPT ([MS-ODRAW] §2.2.9): six
/// bytes each, the complex values after them in the same order.
fn properties(b: &[u8], r: Record, s: &mut Shape) {
    let count = usize::from(r.instance);
    let mut complex = r.body.saturating_add(count * 6).min(r.end);
    for i in 0..count.min((r.end - r.body) / 6) {
        let at = r.body + i * 6;
        let (Some(id), Some(op)) = (u16_at(b, at), u32_at(b, at + 2)) else {
            break;
        };
        // fComplex: op is the size of the value.
        if id & 0x8000 != 0 {
            let value = complex..complex.saturating_add(op as usize).min(r.end);
            complex = value.end;
            // gtextUNICODE ([MS-ODRAW] §2.3.22.1)
            if id & 0x3FFF == 0x00C0 {
                let units: Vec<u16> = b[value]
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .take_while(|&u| u != 0)
                    .collect();
                s.word_art = Some(String::from_utf16_lossy(&units));
            }
        }
        match id & 0x3FFF {
            0x0104 if op != 0 => s.pib = Some(op), // pib ([MS-ODRAW] §2.3.23.5)
            0x0105 if op != 0 => s.linked = true,  // pibName (§2.3.23.7)
            0x0080 if op != 0 => s.has_text = true, // lTxid (§2.3.21.1)
            _ => {},
        }
    }
}

/// How deep groups may nest. Word nests a handful.
const MAX_GROUP_DEPTH: u8 = 32;

/// Collect the shapes of a drawing or group, each with the id of the outermost
/// shape that holds it (`top`, its own outside a group), which is the one the
/// text anchors.
fn walk(b: &[u8], holder: Record, top: Option<u32>, depth: u8, out: &mut Vec<(u32, Shape)>) {
    if depth > MAX_GROUP_DEPTH {
        return;
    }
    let mut top = top;
    for (i, r) in records(b, holder.body, holder.end).enumerate() {
        match r.ty {
            SP_CONTAINER => {
                let s = shape(b, r);
                // A group's first shape is the group itself; the first of the
                // drawing's own group is the page, which nothing anchors.
                if i == 0 && depth == 1 {
                    continue;
                }
                if i == 0 && depth > 1 {
                    top = top.or(Some(s.spid));
                }
                out.push((top.unwrap_or(s.spid), s));
            },
            SPGR_CONTAINER => walk(b, r, top, depth + 1, out),
            _ => {},
        }
    }
}

/// The document's drawings: the pictures it stores, and the shapes of the main
/// text and of the header document.
#[derive(Default)]
struct Drawings {
    store: Vec<Option<BlipAt>>,
    shapes: [Vec<(u32, Shape)>; 2],
}

/// Read an OfficeArtContent ([MS-DOC] §2.9.171).
fn drawings(word: &[u8], table: &[u8]) -> Drawings {
    let mut out = Drawings::default();
    let (fc, lcb) = pair(word, DGG_INFO);
    let end = (fc as usize).saturating_add(lcb as usize).min(table.len());
    let Some(group) = records(table, fc as usize, end).next() else {
        return out;
    };
    if group.ty != DGG_CONTAINER {
        return out;
    }
    for r in records(table, group.body, group.end) {
        if r.ty == BSTORE_CONTAINER {
            out.store = records(table, r.body, r.end)
                .map(|r| blip_of(table, r, word))
                .collect();
        }
    }
    // OfficeArtWordDrawing ([MS-DOC] §2.9.172): which document, then its
    // drawing.
    let mut at = group.end;
    while at < end {
        let document = usize::from(table[at] & 1);
        let Some(drawing) = records(table, at + 1, end).next() else {
            break;
        };
        if drawing.ty != DG_CONTAINER {
            break;
        }
        walk(table, drawing, None, 0, &mut out.shapes[document]);
        at = drawing.end;
    }
    out
}

/// Copies the store's pictures that drawings show, each once, and no more bytes
/// than the streams they are in or the picture bytes a document may hold
/// (`limits::max_image_bytes`).
struct Kept<'a> {
    word: &'a [u8],
    table: &'a [u8],
    store: &'a [Option<BlipAt>],
    copies: HashMap<u32, Option<Arc<[u8]>>>,
    left: usize,
}

impl Kept<'_> {
    /// Picture `pib` of the store, 1-based.
    fn take(&mut self, pib: u32) -> Option<(ImageFormat, Blip)> {
        let blip = self.store.get((pib as usize).checked_sub(1)?)?.as_ref()?;
        let bytes = self
            .copies
            .entry(pib)
            .or_insert_with(|| {
                let stream = if blip.delayed { self.word } else { self.table };
                let bytes = stream.get(blip.bytes.clone())?;
                self.left = self.left.checked_sub(bytes.len())?;
                Some(Arc::from(bytes))
            })
            .clone()?;
        Some((blip.format, Blip::Kept(bytes)))
    }
}

/// What a `PICFAndOfficeArtData` ([MS-DOC] §2.9.192) says of its picture.
#[derive(Clone, Default)]
struct Inline {
    shape_type: u16,
    is_picture: bool,
    ole: bool,
    has_text: bool,
    blip: Option<(ImageFormat, Blip)>,
}

/// Read the one at `at`, whose bytes end by `end`.
fn inline(data: &[u8], at: usize, end: usize) -> Option<Inline> {
    // The PICF header up to its mfp.mm ([MS-DOC] §2.9.190).
    if end < at.checked_add(8)? {
        return None;
    }
    let mut out = Inline::default();
    let mut art = at + usize::from(u16_at(data, at + 4)?);
    let mm = u16_at(data, at + 6)?;
    // MM_SHAPE, and MM_SHAPEFILE, which puts the linked picture's name first.
    if mm != 0x64 && mm != 0x66 {
        // A metafile or bitmap right after the header.
        out.is_picture = true;
        out.blip = picf_picture_at(data, at).map(|(image, _)| (image.format, Blip::Picf(at)));
        return Some(out);
    }
    if mm == 0x66 {
        if art >= end {
            return None;
        }
        art += 1 + usize::from(*data.get(art)?);
    }
    for (i, r) in records(data, art, end).enumerate() {
        if i == 0 && r.ty == SP_CONTAINER {
            let s = shape(data, r);
            out.shape_type = s.shape_type;
            out.is_picture = s.is_picture();
            out.ole = s.flags & FSP_OLE != 0;
            out.has_text = s.has_text;
        } else if let Some(blip) = blip_of(data, r, &[]) {
            out.is_picture = true;
            out.blip = Some((blip.format, Blip::Data(blip.bytes)));
            break;
        }
    }
    Some(out)
}

/// The paragraphs of `all` (sorted by `cp_end`) that end in `(from, to]`.
fn within(all: &[DocParagraph], from: u32, to: u32) -> Range<usize> {
    let a = all.partition_point(|p| p.cp_end <= from);
    let b = all.partition_point(|p| p.cp_end <= to);
    a..b.max(a)
}

/// The characters a mark of the text stands for leave no text
/// (`sanitize_text`), as [`offsets_in_paragraphs`] counts them.
fn leaves_no_text(unit: u16) -> bool {
    matches!(unit, 0x01 | 0x02 | 0x05 | 0x08 | 0x13..=0x15 | 0x1F)
}

/// The outermost fields of the story text `units` (`first` the CP of
/// `units[0]`), read in one pass: each field's instruction, its result as its
/// paragraph's text has it, and the CP where that result starts (`None` for a
/// field with none). The result counts what [`offsets_in_paragraphs`] counts:
/// a character outside every instruction that is no mark (a tab too), a
/// surrogate pair once, what an enclosed character gives where its field
/// closes.
fn story_fields(
    units: &[u16],
    first: u32,
    is_excluded: impl Fn(u32) -> bool,
) -> Vec<(String, String, Option<u32>)> {
    let mut out = Vec::new();
    let mut open = OpenFields::default();
    let (mut depth, mut in_result) = (0usize, false);
    let (mut instruction, mut result, mut start) = (String::new(), String::new(), None);
    let mut after_high = false;
    for (k, &unit) in units.iter().enumerate() {
        let Some(cp) = u32::try_from(k).ok().and_then(|k| first.checked_add(k)) else {
            break;
        };
        if is_excluded(cp) {
            continue;
        }
        let low = after_high && (0xDC00..0xE000).contains(&unit);
        after_high = (0xD800..0xDC00).contains(&unit);
        // In its instruction: the innermost open field has no separator yet.
        let in_instruction = open.in_result.last() == Some(&false);
        let enclosed = open.step(unit);
        match unit {
            0x13 => {
                depth += 1;
                if depth == 1 {
                    in_result = false;
                    instruction.clear();
                    result.clear();
                    start = None;
                }
            },
            0x14 if depth == 1 => in_result = true,
            0x15 if depth > 0 => {
                depth -= 1;
                if let Some(text) = enclosed.filter(|_| depth > 0 && in_result) {
                    start.get_or_insert(cp);
                    result.push_str(&text);
                }
                if depth == 0 {
                    out.push((instruction.trim().to_string(), std::mem::take(&mut result), start));
                }
            },
            _ if depth == 0 || leaves_no_text(unit) || low => {},
            _ if !in_result => {
                if in_instruction {
                    instruction.extend(char_at(units, k).filter(|c| !c.is_control()));
                }
            },
            _ if open.in_instruction == 0 => {
                start.get_or_insert(cp);
                result.push(char_at(units, k).unwrap_or(char::REPLACEMENT_CHARACTER));
            },
            _ => {},
        }
    }
    out
}

/// The character at `units[k]`: a high surrogate with the low one after it as
/// one; `None` for a surrogate on its own.
fn char_at(units: &[u16], k: usize) -> Option<char> {
    let unit = *units.get(k)?;
    if (0xD800..0xDC00).contains(&unit) {
        let low = *units.get(k + 1)?;
        return char::decode_utf16([unit, low]).next()?.ok();
    }
    char::from_u32(u32::from(unit))
}

/// For each section, whether its first page has a header and footer of its own
/// (`sprmSFTitlePage`, 0x300A, [MS-DOC] §2.6.4). `seds` is where the `Sed`s start.
fn title_pages(word: &[u8], table: &[u8], sections: usize, seds: usize) -> Vec<bool> {
    // Sections that share a property list are read once; lists that overlap
    // are read for as long as they add up to the stream.
    let mut seen: HashMap<u32, bool> = HashMap::new();
    let mut left = word.len();
    (0..sections)
        .map(|i| {
            // Sed.fcSepx ([MS-DOC] §2.9.243)
            let Some(at) = u32_at(table, seds + i * 12 + 2).filter(|&at| at != u32::MAX) else {
                return false;
            };
            *seen.entry(at).or_insert_with(|| {
                let at = at as usize;
                let list = u16_at(word, at)
                    .and_then(|cb| word.get(at + 2..at + 2 + usize::from(cb)))
                    .unwrap_or_default();
                if list.len() > left {
                    return false;
                }
                left -= list.len();
                super::sprm::parse_grpprl(list)
                    .iter()
                    .rfind(|s| s.opcode == 0x300A)
                    .is_some_and(|s| s.operand.first().is_some_and(|&b| b != 0))
            })
        })
        .collect()
}

/// Read the parts of a document.
pub(super) fn read(src: &Source<'_>) -> DocParts {
    let Source {
        word,
        table,
        data,
        fib,
        ..
    } = *src;
    // Where each story starts: main text, footnotes, headers, comments,
    // endnotes, text boxes, header text boxes; then the end.
    let mut starts = [0u32; 8];
    for (i, len) in [
        fib.text_len,
        fib.footnote_len,
        fib.header_len,
        fib.comment_len,
        fib.endnote_len,
        fib.textbox_len,
        fib.header_textbox_len,
    ]
    .into_iter()
    .enumerate()
    {
        starts[i + 1] = starts[i].saturating_add(len);
    }
    let units = units(word, src.pieces, starts[7], fib.lid);
    let total = units.len() as u32;
    let visible = outside_instructions(&units, &starts);
    let excluded = resolve_excluded_cp_ranges(src.runs, total);
    let is_excluded = |cp: u32| {
        let i = excluded.partition_point(|&(a, _)| a <= cp);
        i > 0 && cp < excluded[i - 1].1
    };
    let shown = |cp: u32| visible.get(cp as usize) == Some(&true) && !is_excluded(cp);

    // The header document: six separators for notes, then six stories for each
    // section ([MS-DOC] §2.8.22); the last CP bounds nothing.
    let mut hdd = bounds(table, pair(word, PLCF_HDD), 0).map_or_else(Vec::new, |(cps, _)| cps);
    hdd.pop();
    let offsets = OnceCell::new();
    let story_offsets = OnceCell::new();
    // The fields of the story text in [a, b), and where their results are.
    let fields_and_places = |a: u32, b: u32| {
        let story_units = units
            .get(a as usize..(b as usize).min(units.len()))
            .unwrap_or_default();
        let offsets: &Vec<u32> = story_offsets.get_or_init(|| {
            offsets_in_paragraphs(&units, src.main.iter().chain(src.stories), is_excluded)
        });
        story_fields(story_units, a, is_excluded)
            .into_iter()
            .map(|(instruction, result, cp)| {
                let place = cp.and_then(|cp| {
                    let paragraph = src.stories.partition_point(|p| p.cp_end <= cp);
                    (paragraph < src.stories.len())
                        .then(|| Some((paragraph, *offsets.get(cp as usize)? as usize)))
                        .flatten()
                });
                ((instruction, result), place)
            })
            .unzip::<_, _, Vec<_>, Vec<_>>()
    };
    let place = |header: bool, cp: u32| {
        let paragraph = || {
            let offsets: &Vec<u32> =
                offsets.get_or_init(|| offsets_in_paragraphs(&units, src.main.iter(), is_excluded));
            let offset = *offsets.get(cp as usize)?;
            Some((src.main.partition_point(|p| p.cp_end <= cp), offset as usize))
        };
        let header_story = || {
            let i = hdd.partition_point(|&c| c <= cp).checked_sub(7)?;
            (i + 7 < hdd.len()).then_some((i / 6, i % 6))
        };
        Place {
            header,
            cp,
            paragraph: if header { None } else { paragraph() },
            header_story: if header { header_story() } else { None },
            text_box: None,
        }
    };

    let mut out = DocParts::default();
    let Drawings { store, shapes } = drawings(word, table);
    let mut kept = Kept {
        word,
        table,
        store: &store,
        copies: HashMap::new(),
        left: word
            .len()
            .saturating_add(table.len())
            .min(crate::limits::max_image_bytes()),
    };

    // The main text's and the header document's anchors (Spa, [MS-DOC]
    // §2.9.253): the CP of each shape id.
    let anchors = [(PLC_SPA_MOM, fib.text_len), (PLC_SPA_HDR, fib.header_len)].map(|(i, len)| {
        let mut anchors = HashMap::new();
        if let Some((cps, spas)) = plc(table, pair(word, i), 26) {
            for (k, &cp) in cps[..cps.len() - 1].iter().enumerate() {
                if let Some(spid) = u32_at(table, spas + k * 26).filter(|_| cp < len) {
                    anchors.entry(spid).or_insert(cp);
                }
            }
        }
        anchors
    });
    let anchor_of_shape = [0, 1].map(|w| {
        shapes[w]
            .iter()
            .filter_map(|(top, s)| Some((s.spid, *anchors[w].get(top)?)))
            .collect::<HashMap<u32, u32>>()
    });
    for (w, base) in [(0, 0), (1, starts[HEADERS])] {
        for (top, s) in &shapes[w] {
            // The shape that stands for a whole group draws nothing.
            let Some(&cp) = anchors[w].get(top).filter(|_| s.flags & FSP_GROUP == 0) else {
                continue;
            };
            let (format, blip) = s.pib.and_then(|pib| kept.take(pib)).unzip();
            out.drawings.push(DrawingPart {
                place: place(w == 1, cp),
                placement: Placement::Floating,
                shape_type: s.shape_type,
                is_picture: s.is_picture(),
                format,
                ole: s.flags & FSP_OLE != 0,
                shown: shown(base.saturating_add(cp)),
                has_text: s.has_text,
                word_art: s.word_art.clone(),
                blip,
            });
        }
    }

    // The text boxes (FTXBXS, [MS-DOC] §2.9.106): the last entry and the
    // reusable ones are none.
    let mut boxes: Vec<(u32, u32, usize, u32)> = Vec::new();
    for (w, i, base, len) in [
        (0, PLCFTXBX_TXT, starts[5], fib.textbox_len),
        (1, PLCF_HDRTXBX_TXT, starts[6], fib.header_textbox_len),
    ] {
        let Some((cps, entries)) = bounds(table, pair(word, i), 22) else {
            continue;
        };
        for k in 0..cps.len().saturating_sub(2) {
            let at = entries + k * 22;
            let reusable = u16_at(table, at + 8) != Some(0);
            let Some(lid) = u32_at(table, at + 14).filter(|_| !reusable && cps[k + 1] <= len)
            else {
                continue;
            };
            let (a, b) = (base.saturating_add(cps[k]), base.saturating_add(cps[k + 1]));
            boxes.push((a, b, w, lid));
            let anchor = anchor_of_shape[w].get(&lid).copied();
            let (fields, field_places) = fields_and_places(a, b);
            out.text_boxes.push(TextBoxPart {
                anchor: anchor.map(|cp| place(w == 1, cp)),
                shown: anchor.is_none_or(|cp| {
                    let base = if w == 1 { starts[HEADERS] } else { 0 };
                    shown(base.saturating_add(cp))
                }),
                header: w == 1,
                paragraphs: within(src.stories, a, b),
                fields,
                field_places,
            });
        }
    }

    // The inline pictures: each U+0001 whose run says where in the Data stream
    // its picture is. One place is read once, and places that overlap are read
    // for as long as they add up to a few times the stream.
    let with_picture = [0, 1].map(|w| {
        shapes[w]
            .iter()
            .filter(|(_, s)| s.pib.is_some())
            .map(|(_, s)| s.spid)
            .collect::<HashSet<u32>>()
    });
    let mut read: HashMap<u32, Option<Inline>> = HashMap::new();
    let mut left = data.len().saturating_mul(4);
    let mut next = 0;
    for &(a, b, ref props) in src.runs {
        let cps = a.max(next)..b.min(total);
        next = next.max(b);
        let Some(rare) = props.rare.as_ref().filter(|r| !r.f_data) else {
            continue;
        };
        let Some(at) = rare.pic_location else {
            continue;
        };
        for cp in cps {
            if units[cp as usize] != 0x01 {
                continue;
            }
            let picture = read.entry(at).or_insert_with(|| {
                let at = at as usize;
                let size = u32_at(data, at)? as usize;
                let end = at.saturating_add(size).min(data.len());
                left = left.checked_sub(end - at)?;
                inline(data, at, end)
            });
            let Some(picture) = picture.clone() else {
                continue;
            };
            let story = starts.partition_point(|&s| s <= cp) - 1;
            let mut at = if story == HEADERS {
                place(true, cp - starts[HEADERS])
            } else {
                place(false, cp)
            };
            let i = boxes.partition_point(|&(a, ..)| a <= cp);
            if let Some(&(_, _, w, lid)) = boxes[..i].last().filter(|b| cp < b.1) {
                // An embedded object that floats is a picture shape whose own
                // text box holds the object's field, with the same picture.
                if with_picture[w].contains(&lid) {
                    continue;
                }
                at.text_box = Some(i - 1);
            }
            let (format, blip) = picture.blip.unzip();
            out.drawings.push(DrawingPart {
                place: at,
                placement: Placement::Inline,
                shape_type: picture.shape_type,
                is_picture: picture.is_picture,
                format,
                ole: rare.f_ole2 || picture.ole,
                shown: shown(cp),
                has_text: picture.has_text,
                word_art: None,
                blip,
            });
        }
    }
    out.drawings.sort_by_key(|d| (d.place.header, d.place.cp));

    for (endnote, refs, texts, base, len) in [
        (false, PLCFFND_REF, PLCFFND_TXT, starts[1], fib.footnote_len),
        (true, PLCFEND_REF, PLCFEND_TXT, starts[4], fib.endnote_len),
    ] {
        let (Some((marks, entries)), Some((cps, _))) =
            (plc(table, pair(word, refs), 2), bounds(table, pair(word, texts), 0))
        else {
            continue;
        };
        for (k, (&mark, text)) in marks[..marks.len() - 1]
            .iter()
            .zip(cps.windows(2))
            .enumerate()
        {
            if text[1] > len || mark >= fib.text_len {
                continue;
            }
            let auto = u16_at(table, entries + 2 * k).unwrap_or(0) != 0;
            let typed = || {
                let end = mark.saturating_add(1);
                decode_cp_range_symbols(word, src.pieces, mark, end, fib.lid, src.symbols)
                    .0
                    .chars()
                    .next()
            };
            out.notes.push(NotePart {
                endnote,
                mark: place(false, mark),
                shown: shown(mark),
                auto,
                custom: if auto { None } else { typed() },
                paragraphs: within(
                    src.stories,
                    base.saturating_add(text[0]),
                    base.saturating_add(text[1]),
                ),
            });
        }
    }

    // Dop.fFacingPages ([MS-DOC] §2.7.2).
    let (dop, dop_size) = pair(word, DOP);
    let facing = dop_size > 0 && table.get(dop as usize).is_some_and(|b| b & 1 != 0);
    if let Some((cps, seds)) = plc(table, pair(word, PLCF_SED), 12) {
        out.sections = cps.len() - 1;
        let title_pages = title_pages(word, table, out.sections, seds);
        // For each story, the part that states it last.
        let mut stated: [Option<usize>; 6] = [None; 6];
        // A section past the end of PlcfHdd states no story: it shows the ones
        // before it.
        for (section, &title_page) in title_pages.iter().enumerate() {
            for story in 0..6 {
                let at = 6 + section * 6 + story;
                // A story ends with a mark of its own, after its text's.
                if let (Some(&a), Some(&b)) = (hdd.get(at), hdd.get(at + 1))
                    && b > a
                    && b <= fib.header_len
                {
                    stated[story] = Some(out.headers.len());
                    let a = starts[HEADERS].saturating_add(a);
                    let b = starts[HEADERS].saturating_add(b - 1);
                    let (fields, field_places) = fields_and_places(a, b);
                    out.headers.push(HeaderPart {
                        section,
                        story,
                        used: match story {
                            0 | 2 => facing,
                            4 | 5 => false,
                            _ => true,
                        },
                        paragraphs: within(src.stories, a, b),
                        fields,
                        field_places,
                    });
                }
                if story >= 4 && title_page {
                    if let Some(i) = stated[story] {
                        out.headers[i].used = true;
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A field's result is as many characters as its paragraph's text has for
    /// it, from where that text has its first: a tab and a character past
    /// U+FFFF count, a nested field's instruction does not; the instruction has
    /// a nested field's.
    #[test]
    fn test_a_field_is_read_in_one_pass() {
        let text = "\u{13}= \u{13}PAGE\u{14}2\u{15} - 1\u{14}\u{1F600}\t\u{201C}1\u{15}";
        let units: Vec<u16> = text.encode_utf16().collect();
        let fields = story_fields(&units, 10, |_| false);
        let first = text.encode_utf16().position(|u| u == 0xD83D).unwrap() as u32;
        assert_eq!(
            fields,
            [("= PAGE - 1".to_string(), "\u{1F600}\t\u{201C}1".to_string(), Some(10 + first))]
        );
        // A field with no result has no place; one left open is no field.
        let units: Vec<u16> = "\u{13}PAGE\u{15}\u{13}NUMPAGES\u{14}3"
            .encode_utf16()
            .collect();
        assert_eq!(story_fields(&units, 0, |_| false), [("PAGE".to_string(), String::new(), None)]);
    }
}
