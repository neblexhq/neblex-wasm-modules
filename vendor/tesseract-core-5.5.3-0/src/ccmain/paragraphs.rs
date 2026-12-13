//! Port of ccmain/paragraphs.{h,cpp} and paragraphs_internal.h: the data model
//! and the language model the paragraph detection is built on.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::textord::blobgrid::GridBox;

/// `RowInfo` (paragraphs.h:38): everything the paragraph detection needs to
/// know about one text line. It is deliberately tiny so the algorithm can be
/// tested away from the rest of Tesseract.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowInfo {
    /// The full UTF-8 text of the line.
    pub text: String,
    /// Whether the majority of the text is left-to-right.
    pub ltr: bool,
    /// Does the line contain leader dots?
    pub has_leaders: bool,
    /// Does the line have a drop cap?
    pub has_drop_cap: bool,
    /// Distance to the left pblock boundary in pixels.
    pub pix_ldistance: i32,
    /// Distance to the right pblock boundary in pixels.
    pub pix_rdistance: i32,
    /// Guessed x-height for the line.
    pub pix_xheight: f32,
    /// Average space between words in pixels.
    pub average_interword_space: i32,
    pub num_words: i32,
    /// The leftmost word's box, in normalized (horizontal) space.
    pub lword_box: GridBox,
    /// The rightmost word's box, in normalized (horizontal) space.
    pub rword_box: GridBox,
    pub lword_text: String,
    pub rword_text: String,
    pub lword_indicates_list_item: bool,
    pub lword_likely_starts_idea: bool,
    pub lword_likely_ends_idea: bool,
    pub rword_indicates_list_item: bool,
    pub rword_likely_starts_idea: bool,
    pub rword_likely_ends_idea: bool,
}

/// `LineType` (paragraphs_internal.h:48).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineType {
    /// The first line of a paragraph.
    Start,
    /// A continuation line of a paragraph.
    Body,
    /// No clues.
    Unknown,
    /// Matches for both start and body.
    Multiple,
}

/// A reference to a paragraph model. The C++ compares model *pointers*, and
/// two of them are the special "crown" models; the port names those cases
/// instead of pointing at globals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelRef {
    /// `kCrownLeft` — the first, un-indented paragraph of a run of body text,
    /// hypothesised as left aligned.
    CrownLeft,
    /// `kCrownRight` — the same, right aligned.
    CrownRight,
    /// A real model, by its index in the theory's list.
    Model(usize),
}

/// `StrongModel` (paragraphs_internal.h:69): a model that is not one of the
/// two crown placeholders.
pub fn strong_model(model: Option<ModelRef>) -> bool {
    !matches!(
        model,
        None | Some(ModelRef::CrownLeft) | Some(ModelRef::CrownRight)
    )
}

/// `LineHypothesis` (paragraphs_internal.h:73).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineHypothesis {
    pub ty: LineType,
    pub model: Option<ModelRef>,
}

/// `RowScratchRegisters` (paragraphs_internal.h:95): the data the paragraph
/// detection generates for one `RowInfo`.
#[derive(Clone, Debug, Default)]
pub struct RowScratchRegisters {
    /// `ri_` — the row this was made from.
    pub ri: RowInfo,
    /// The four constants of the horizontal white-space box model, always
    /// holding `ri.pix_ldistance = lmargin + lindent` and
    /// `ri.pix_rdistance = rindent + rmargin`.
    pub lmargin: i32,
    pub lindent: i32,
    pub rindent: i32,
    pub rmargin: i32,
    /// Hypotheses of either a start or a body line.
    pub hypotheses: Vec<LineHypothesis>,
}

impl RowScratchRegisters {
    /// `RowScratchRegisters::Init` (paragraphs.cpp:553).
    pub fn init(row: &RowInfo) -> Self {
        RowScratchRegisters {
            ri: row.clone(),
            lmargin: 0,
            lindent: row.pix_ldistance,
            rmargin: 0,
            rindent: row.pix_rdistance,
            hypotheses: Vec::new(),
        }
    }

    /// `RowScratchRegisters::GetLineType` (paragraphs.cpp:561): the line type
    /// implied by all the hypotheses, whatever model they name.
    pub fn get_line_type(&self) -> LineType {
        if self.hypotheses.is_empty() {
            return LineType::Unknown;
        }
        let mut has_start = false;
        let mut has_body = false;
        for h in &self.hypotheses {
            match h.ty {
                LineType::Start => has_start = true,
                LineType::Body => has_body = true,
                _ => {}
            }
        }
        if has_start && has_body {
            LineType::Multiple
        } else if has_start {
            LineType::Start
        } else {
            LineType::Body
        }
    }

    /// `RowScratchRegisters::GetLineType(model)` (paragraphs.cpp:586).
    pub fn get_line_type_of(&self, model: Option<ModelRef>) -> LineType {
        if self.hypotheses.is_empty() {
            return LineType::Unknown;
        }
        let mut has_start = false;
        let mut has_body = false;
        for h in &self.hypotheses {
            if h.model != model {
                continue;
            }
            match h.ty {
                LineType::Start => has_start = true,
                LineType::Body => has_body = true,
                _ => {}
            }
        }
        if has_start && has_body {
            LineType::Multiple
        } else if has_start {
            LineType::Start
        } else {
            LineType::Body
        }
    }

    /// `RowScratchRegisters::SetStartLine` (paragraphs.cpp:614): mark this as a
    /// start line, naming no model.
    pub fn set_start_line(&mut self) {
        let current = self.get_line_type();
        if current == LineType::Unknown || current == LineType::Body {
            push_back_new(
                &mut self.hypotheses,
                LineHypothesis {
                    ty: LineType::Start,
                    model: None,
                },
            );
        }
    }

    /// `RowScratchRegisters::SetBodyLine` (paragraphs.cpp:624).
    pub fn set_body_line(&mut self) {
        let current = self.get_line_type();
        if current == LineType::Unknown || current == LineType::Start {
            push_back_new(
                &mut self.hypotheses,
                LineHypothesis {
                    ty: LineType::Body,
                    model: None,
                },
            );
        }
    }

    /// `RowScratchRegisters::AddStartLine` (paragraphs.cpp:634): record that
    /// the row fits as a start line of the model, replacing the model-less
    /// start hypothesis if there was one.
    pub fn add_start_line(&mut self, model: ModelRef) {
        push_back_new(
            &mut self.hypotheses,
            LineHypothesis {
                ty: LineType::Start,
                model: Some(model),
            },
        );
        self.hypotheses
            .retain(|h| !(h.ty == LineType::Start && h.model.is_none()));
    }

    /// `RowScratchRegisters::AddBodyLine` (paragraphs.cpp:642).
    pub fn add_body_line(&mut self, model: ModelRef) {
        push_back_new(
            &mut self.hypotheses,
            LineHypothesis {
                ty: LineType::Body,
                model: Some(model),
            },
        );
        self.hypotheses
            .retain(|h| !(h.ty == LineType::Body && h.model.is_none()));
    }

    /// `RowScratchRegisters::StartHypotheses` (paragraphs.cpp:650): append every
    /// strong model under which the row is a start line.
    pub fn start_hypotheses(&self, models: &mut Vec<ModelRef>) {
        for h in &self.hypotheses {
            if h.ty == LineType::Start && strong_model(h.model) {
                if let Some(m) = h.model {
                    push_back_new(models, m);
                }
            }
        }
    }

    /// `RowScratchRegisters::StrongHypotheses` (paragraphs.cpp:658).
    pub fn strong_hypotheses(&self, models: &mut Vec<ModelRef>) {
        for h in &self.hypotheses {
            if strong_model(h.model) {
                if let Some(m) = h.model {
                    push_back_new(models, m);
                }
            }
        }
    }

    /// `RowScratchRegisters::NonNullHypotheses` (paragraphs.cpp:666).
    pub fn non_null_hypotheses(&self, models: &mut Vec<ModelRef>) {
        for h in &self.hypotheses {
            if let Some(m) = h.model {
                push_back_new(models, m);
            }
        }
    }

    /// `RowScratchRegisters::UniqueStartHypothesis` (paragraphs.cpp:674).
    pub fn unique_start_hypothesis(&self) -> Option<ModelRef> {
        if self.hypotheses.len() != 1 || self.hypotheses[0].ty != LineType::Start {
            return None;
        }
        self.hypotheses[0].model
    }

    /// `RowScratchRegisters::UniqueBodyHypothesis` (paragraphs.cpp:681).
    pub fn unique_body_hypothesis(&self) -> Option<ModelRef> {
        if self.hypotheses.len() != 1 || self.hypotheses[0].ty != LineType::Body {
            return None;
        }
        self.hypotheses[0].model
    }

    /// `RowScratchRegisters::DiscardNonMatchingHypotheses`
    /// (paragraphs.cpp:689).
    pub fn discard_non_matching_hypotheses(&mut self, models: &[ModelRef]) {
        if models.is_empty() {
            return;
        }
        self.hypotheses
            .retain(|h| h.model.is_some_and(|m| models.contains(&m)));
    }

    /// `RowScratchRegisters::OffsideIndent` (paragraphs_internal.h:143): the
    /// indentation on the side opposite the aligned one.
    pub fn offside_indent(&self, just: ParagraphJustification) -> i32 {
        match just {
            ParagraphJustification::Right => self.lindent,
            ParagraphJustification::Left => self.rindent,
            _ => self.lindent.max(self.rindent),
        }
    }

    /// `RowScratchRegisters::AlignsideIndent` (paragraphs_internal.h:155): the
    /// indentation on the aligned side.
    pub fn alignside_indent(&self, just: ParagraphJustification) -> i32 {
        match just {
            ParagraphJustification::Right => self.rindent,
            ParagraphJustification::Left => self.lindent,
            _ => self.lindent.max(self.rindent),
        }
    }
}

/// `ParagraphJustification` (publictypes.h) — the alignment of a paragraph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParagraphJustification {
    Unknown,
    Left,
    Right,
    Center,
}

/// `push_back_new` (generichelpers.h): append the value unless it is already
/// there.
fn push_back_new<T: PartialEq>(v: &mut Vec<T>, value: T) {
    if !v.contains(&value) {
        v.push(value);
    }
}

/// `IsLatinLetter` — the ASCII form the language model uses.
fn is_latin_letter(ch: char) -> bool {
    ch.is_ascii_alphabetic()
}

/// `IsOpeningPunct` (paragraphs.cpp:209). Used by the word attribute
/// classification, which lands with the rest of the language model.
#[allow(dead_code)]
fn is_opening_punct(ch: char) -> bool {
    "'\"({[".contains(ch)
}

/// `IsTerminalPunct` (paragraphs.cpp:213). Used by the word attribute
/// classification, which lands with the rest of the language model.
#[allow(dead_code)]
fn is_terminal_punct(ch: char) -> bool {
    ":'\".?!]})".contains(ch)
}

/// `SkipChars(str, toskip)` (paragraphs.cpp:218).
fn skip_chars_in<'a>(s: &'a str, toskip: &str) -> &'a str {
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if !toskip.contains(c) {
            break;
        }
        rest = &rest[c.len_utf8()..];
    }
    rest
}

/// `SkipChars(str, skip)` (paragraphs.cpp:225).
fn skip_chars_while(s: &str, skip: fn(char) -> bool) -> &str {
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if !skip(c) {
            break;
        }
        rest = &rest[c.len_utf8()..];
    }
    rest
}

/// `SkipOne` (paragraphs.cpp:232).
fn skip_one<'a>(s: &'a str, toskip: &str) -> &'a str {
    if let Some(c) = s.chars().next() {
        if toskip.contains(c) {
            return &s[c.len_utf8()..];
        }
    }
    s
}

/// `LikelyListNumeral` (paragraphs.cpp:242): whether the word looks like a
/// numeral marker that could start a list item — `A`, `iii.`, `(2)`, `3.5.`,
/// `[C-4]`.
fn likely_list_numeral(word: &str) -> bool {
    const K_ROMANS: &str = "ivxlmdIVXLMD";
    const K_DIGITS: &str = "012345789";
    const K_OPEN: &str = "[{(";
    const K_SEP: &str = ":;-.,";
    const K_CLOSE: &str = "]})";
    let mut num_segments = 0;
    let mut pos = word;
    while !pos.is_empty() && num_segments < 3 {
        // Skip up to two open brackets.
        let numeral_start = skip_one(skip_one(pos, K_OPEN), K_OPEN);
        let mut numeral_end = skip_chars_in(numeral_start, K_ROMANS);
        if numeral_end == numeral_start {
            numeral_end = skip_chars_in(numeral_start, K_DIGITS);
            if numeral_end == numeral_start {
                // A single latin letter will do.
                numeral_end = skip_chars_while(numeral_start, is_latin_letter);
                if numeral_end.len() + 1 != numeral_start.len() {
                    break;
                }
            }
        }
        // Some sort of numeral: move past its trailing brackets and punctuation.
        num_segments += 1;
        pos = skip_chars_in(skip_chars_in(numeral_end, K_CLOSE), K_SEP);
        if pos.len() == numeral_end.len() {
            break;
        }
    }
    pos.is_empty()
}

/// `LikelyListMark` (paragraphs.cpp:278): a single list-mark character.
fn likely_list_mark(word: &str) -> bool {
    const K_LIST_MARKS: &str = "0Oo*.,+.";
    let mut chars = word.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => K_LIST_MARKS.contains(c),
        _ => false,
    }
}

/// `AsciiLikelyListItem` (paragraphs.cpp:283).
pub fn ascii_likely_list_item(word: &str) -> bool {
    likely_list_mark(word) || likely_list_numeral(word)
}

/// `RecomputeMarginsAndClearHypotheses` (paragraphs.cpp:1612): clear every
/// hypothesis in [start, end) and reset each row's margins so that the
/// `percentile` value of the left and right row edges becomes ignorable —
/// i.e. the margin is pulled in to that edge and the indent gives up the
/// difference.
pub fn recompute_margins_and_clear_hypotheses(
    rows: &mut [RowScratchRegisters],
    start: usize,
    end: usize,
    percentile: i32,
) {
    if start >= end || end > rows.len() {
        return;
    }
    let mut lmin = rows[start].lmargin + rows[start].lindent;
    let mut lmax = lmin;
    let mut rmin = rows[start].rmargin + rows[start].rindent;
    let mut rmax = rmin;
    for sr in rows[start..end].iter_mut() {
        sr.hypotheses.clear();
        if sr.ri.num_words == 0 {
            continue;
        }
        let l = sr.lmargin + sr.lindent;
        let r = sr.rmargin + sr.rindent;
        lmin = lmin.min(l);
        lmax = lmax.max(l);
        rmin = rmin.min(r);
        rmax = rmax.max(r);
    }
    let mut lefts = crate::ccutil::statistics::Stats::new(lmin, lmax);
    let mut rights = crate::ccutil::statistics::Stats::new(rmin, rmax);
    for sr in rows[start..end].iter() {
        if sr.ri.num_words == 0 {
            continue;
        }
        lefts.add(sr.lmargin + sr.lindent, 1);
        rights.add(sr.rmargin + sr.rindent, 1);
    }
    let pct = f64::from(percentile.clamp(0, 100)) / 100.0;
    // `STATS::ile` goes through double in the C++, and the result is
    // assigned straight to an int there, so truncate here too.
    let ignorable_left = lefts.ile(pct) as i32;
    let ignorable_right = rights.ile(pct) as i32;
    for sr in rows[start..end].iter_mut() {
        let ldelta = ignorable_left - sr.lmargin;
        sr.lmargin += ldelta;
        sr.lindent -= ldelta;
        let rdelta = ignorable_right - sr.rmargin;
        sr.rmargin += rdelta;
        sr.rindent -= rdelta;
    }
}

/// `InterwordSpace` (paragraphs.cpp:1654): the median inter-word space over the
/// rows, never smaller than a third of the word height (and never below two).
pub fn interword_space(rows: &[RowScratchRegisters], row_start: usize, row_end: usize) -> i32 {
    if row_end < row_start + 1 {
        return 1;
    }
    let word_height =
        (rows[row_start].ri.lword_box.height() + rows[row_end - 1].ri.lword_box.height()) / 2;
    let word_width =
        (rows[row_start].ri.lword_box.width() + rows[row_end - 1].ri.lword_box.width()) / 2;
    let mut spacing_widths = crate::ccutil::statistics::Stats::new(0, 4 + word_width);
    for row in rows.iter().take(row_end).skip(row_start) {
        if row.ri.num_words > 1 {
            spacing_widths.add(row.ri.average_interword_space, 1);
        }
    }
    let mut minimum_reasonable_space = word_height / 3;
    if minimum_reasonable_space < 2 {
        minimum_reasonable_space = 2;
    }
    let median = spacing_widths.median() as i32;
    if median > minimum_reasonable_space {
        median
    } else {
        minimum_reasonable_space
    }
}

/// `FirstWordWouldHaveFit` (paragraphs.cpp:1678), knowing the alignment.
pub fn first_word_would_have_fit_with(
    before: &RowScratchRegisters,
    after: &RowScratchRegisters,
    justification: ParagraphJustification,
) -> bool {
    if before.ri.num_words == 0 || after.ri.num_words == 0 {
        return true;
    }
    let mut available_space = if justification == ParagraphJustification::Center {
        before.lindent + before.rindent
    } else {
        before.offside_indent(justification)
    };
    available_space -= before.ri.average_interword_space;
    if before.ri.ltr {
        after.ri.lword_box.width() < available_space
    } else {
        after.ri.rword_box.width() < available_space
    }
}

/// `FirstWordWouldHaveFit` (paragraphs.cpp:1704), without knowing the alignment.
pub fn first_word_would_have_fit(
    before: &RowScratchRegisters,
    after: &RowScratchRegisters,
) -> bool {
    if before.ri.num_words == 0 || after.ri.num_words == 0 {
        return true;
    }
    let mut available_space = before.lindent;
    if before.rindent > available_space {
        available_space = before.rindent;
    }
    available_space -= before.ri.average_interword_space;
    if before.ri.ltr {
        after.ri.lword_box.width() < available_space
    } else {
        after.ri.rword_box.width() < available_space
    }
}

/// `LikelyListMarkUnicode` (paragraphs.cpp:354): the list-mark test for a
/// Unicode code point — ASCII goes through the plain test, and a list of
/// bullet-like code points is accepted directly.
fn likely_list_mark_unicode(ch: char) -> bool {
    if ch.is_ascii() {
        return likely_list_mark(&ch.to_string());
    }
    matches!(
        ch as u32,
        0x00B0
            | 0x2022
            | 0x25E6
            | 0x00B7
            | 0x25A1
            | 0x25A0
            | 0x25AA
            | 0x2B1D
            | 0x25BA
            | 0x25CF
            | 0x25CB
    )
}

/// `UnicodeSpanSkipper` (paragraphs.cpp:299) over a UTF-8 string: the four
/// position advancers. The C++ asks a UNICHARSET for the character classes; the
/// port uses the characters' own Unicode properties, which is the same
/// question for the scripts this test cares about.
struct UnicodeSpanSkipper<'a> {
    chars: Vec<char>,
    _text: &'a str,
}

impl<'a> UnicodeSpanSkipper<'a> {
    fn new(text: &'a str) -> Self {
        UnicodeSpanSkipper {
            chars: text.chars().collect(),
            _text: text,
        }
    }

    fn len(&self) -> usize {
        self.chars.len()
    }

    /// `SkipPunc` (paragraphs.cpp:320).
    fn skip_punc(&self, mut pos: usize) -> usize {
        while pos < self.len() && is_terminal_punct(self.chars[pos]) {
            pos += 1;
        }
        pos
    }

    /// `SkipDigits` (paragraphs.cpp:327).
    fn skip_digits(&self, mut pos: usize) -> usize {
        while pos < self.len() && self.chars[pos].is_numeric() {
            pos += 1;
        }
        pos
    }

    /// `SkipRomans` (paragraphs.cpp:335).
    fn skip_romans(&self, mut pos: usize) -> usize {
        const K_ROMANS: &str = "ivxlmdIVXLMD";
        while pos < self.len() {
            let ch = self.chars[pos];
            if (ch as u32) >= 0xF0 || !K_ROMANS.contains(ch) {
                break;
            }
            pos += 1;
        }
        pos
    }

    /// `SkipAlpha` (paragraphs.cpp:347).
    fn skip_alpha(&self, mut pos: usize) -> usize {
        while pos < self.len() && self.chars[pos].is_alphabetic() {
            pos += 1;
        }
        pos
    }
}

/// `UniLikelyListItem` (paragraphs.cpp:383): the Unicode-aware list-item test,
/// mirroring `AsciiLikelyListItem` but over characters.
pub fn uni_likely_list_item(word: &str) -> bool {
    if word.chars().count() == 1 && likely_list_mark_unicode(word.chars().next().unwrap()) {
        return true;
    }
    let m = UnicodeSpanSkipper::new(word);
    let mut num_segments = 0;
    let mut pos = 0usize;
    while pos < m.len() && num_segments < 3 {
        let numeral_start = m.skip_punc(pos);
        if numeral_start > pos + 1 {
            break;
        }
        let mut numeral_end = m.skip_romans(numeral_start);
        if numeral_end == numeral_start {
            numeral_end = m.skip_digits(numeral_start);
            if numeral_end == numeral_start {
                // A single latin letter will do.
                numeral_end = m.skip_alpha(numeral_start);
                if numeral_end - numeral_start != 1 {
                    break;
                }
            }
        }
        num_segments += 1;
        // Skip any trailing punctuation.
        pos = m.skip_punc(numeral_end);
        if pos == numeral_end {
            break;
        }
    }
    pos == m.len()
}

/// `LeftWordAttributes` (paragraphs.cpp:432): the attributes of the leftmost
/// word of a line from its UTF-8 text — whether it looks like a list marker,
/// whether it is likely to start an idea and whether it is likely to end one.
///
/// This is the C++'s `unicharset == nullptr` branch: the text is treated as
/// mostly ASCII. The unicharset-aware check lives in [`uni_likely_list_item`].
pub fn left_word_attributes(utf8: &str) -> (bool, bool, bool) {
    let (mut is_list, mut starts_idea, mut ends_idea) = (false, false, false);
    if utf8.is_empty() {
        // Empty: it ends an idea.
        return (is_list, starts_idea, true);
    }
    if ascii_likely_list_item(utf8) {
        is_list = true;
        starts_idea = true;
    }
    let start_letter = utf8.chars().next().unwrap();
    if is_opening_punct(start_letter) {
        starts_idea = true;
    }
    if is_terminal_punct(start_letter) {
        ends_idea = true;
    }
    if start_letter.is_ascii_uppercase() {
        starts_idea = true;
    }
    (is_list, starts_idea, ends_idea)
}

/// `RightWordAttributes` (paragraphs.cpp:478): the attributes of the rightmost
/// word of a line — a list marker or an idea that ends in punctuation.
pub fn right_word_attributes(utf8: &str) -> (bool, bool, bool) {
    let (mut is_list, mut starts_idea, mut ends_idea) = (false, false, false);
    if utf8.is_empty() {
        return (is_list, starts_idea, true);
    }
    if ascii_likely_list_item(utf8) {
        is_list = true;
        starts_idea = true;
    }
    let last_letter = utf8.chars().last().unwrap();
    if is_opening_punct(last_letter) || is_terminal_punct(last_letter) {
        ends_idea = true;
    }
    (is_list, starts_idea, ends_idea)
}

/// `Epsilon` (paragraphs.cpp:70): how far a left or right alignment may vary
/// and still count as aligned.
pub fn epsilon(space_pix: i32) -> i32 {
    space_pix * 4 / 5
}

/// `ValidFirstLine` (paragraphs.cpp:1331): whether the row could be the first
/// line of a paragraph of the model.
pub fn valid_first_line(
    rows: &[RowScratchRegisters],
    row: usize,
    model: &crate::ccstruct::ocrpara::ParagraphModel,
) -> bool {
    model.valid_first_line(
        rows[row].lmargin,
        rows[row].lindent,
        rows[row].rindent,
        rows[row].rmargin,
    )
}

/// `ValidBodyLine` (paragraphs.cpp:1340): whether the row could be a body line
/// of the model.
pub fn valid_body_line(
    rows: &[RowScratchRegisters],
    row: usize,
    model: &crate::ccstruct::ocrpara::ParagraphModel,
) -> bool {
    model.valid_body_line(
        rows[row].lmargin,
        rows[row].lindent,
        rows[row].rindent,
        rows[row].rmargin,
    )
}

/// `CrownCompatible` (paragraphs.cpp:1349): whether the two rows can share the
/// crown model — they must agree on the aligned edge.
pub fn crown_compatible(rows: &[RowScratchRegisters], a: usize, b: usize, model: ModelRef) -> bool {
    if model != ModelRef::CrownRight && model != ModelRef::CrownLeft {
        return false;
    }
    let (row_a, row_b) = (&rows[a], &rows[b]);
    if model == ModelRef::CrownRight {
        return crate::ccstruct::ocrpara::nearly_equal(
            row_a.rindent + row_a.rmargin,
            row_b.rindent + row_b.rmargin,
            epsilon(row_a.ri.average_interword_space),
        );
    }
    crate::ccstruct::ocrpara::nearly_equal(
        row_a.lindent + row_a.lmargin,
        row_b.lindent + row_b.lmargin,
        epsilon(row_a.ri.average_interword_space),
    )
}

/// `RowsFitModel` (paragraphs.cpp:1859): whether [start, end) is a single
/// instance of the model — a first line followed by body lines.
pub fn rows_fit_model(
    rows: &[RowScratchRegisters],
    start: usize,
    end: usize,
    model: &crate::ccstruct::ocrpara::ParagraphModel,
) -> bool {
    if start >= end || end > rows.len() {
        return false;
    }
    if !valid_first_line(rows, start, model) {
        return false;
    }
    for i in (start + 1)..end {
        if !valid_body_line(rows, i, model) {
            return false;
        }
    }
    true
}

/// `ParagraphTheory` (paragraphs_internal.h:191): the set of models the
/// detection believes describe the paragraphs.
///
/// The C++ hands out pointers into a vector it also compacts when models are
/// discarded. The port keeps a slot per model and empties the discarded ones,
/// so a `ModelRef` stays valid for the life of the theory.
#[derive(Clone, Debug, Default)]
pub struct ParagraphTheory {
    /// The models, with `None` in the slots of the discarded ones.
    models: Vec<Option<crate::ccstruct::ocrpara::ParagraphModel>>,
    /// The models the theory itself made, which are the only ones it may
    /// discard.
    models_we_added: Vec<usize>,
}

impl ParagraphTheory {
    pub fn new() -> Self {
        ParagraphTheory::default()
    }

    /// The live models, in order.
    pub fn models(
        &self,
    ) -> impl Iterator<Item = (usize, &crate::ccstruct::ocrpara::ParagraphModel)> {
        self.models
            .iter()
            .enumerate()
            .filter_map(|(i, m)| m.as_ref().map(|m| (i, m)))
    }

    /// `ParagraphTheory::AddModel` (paragraphs.cpp:1271): an existing model
    /// that is comparable is returned; otherwise a copy is kept.
    pub fn add_model(&mut self, model: &crate::ccstruct::ocrpara::ParagraphModel) -> ModelRef {
        if let Some((i, _)) = self.models().find(|(_, m)| m.comparable(model)) {
            return ModelRef::Model(i);
        }
        self.models.push(Some(*model));
        let i = self.models.len() - 1;
        self.models_we_added.push(i);
        ModelRef::Model(i)
    }

    /// `ParagraphTheory::DiscardUnusedModels` (paragraphs.cpp:1283): drop the
    /// models we made that nothing uses any more.
    pub fn discard_unused_models(&mut self, used_models: &[ModelRef]) {
        for i in 0..self.models.len() {
            if self.models[i].is_none() || !self.models_we_added.contains(&i) {
                continue;
            }
            if !used_models.contains(&ModelRef::Model(i)) {
                self.models[i] = None;
            }
        }
    }

    /// `ParagraphTheory::NonCenteredModels` (paragraphs.cpp:1312).
    pub fn non_centered_models(&self, models: &mut Vec<ModelRef>) {
        for (i, m) in self.models() {
            if m.justification != ParagraphJustification::Center {
                push_back_new(models, ModelRef::Model(i));
            }
        }
    }

    /// `ParagraphTheory::Fits` (paragraphs.cpp:1302): the first non-centered
    /// model the rows fit perfectly, if any.
    pub fn fits(&self, rows: &[RowScratchRegisters], start: usize, end: usize) -> Option<ModelRef> {
        for (i, m) in self.models() {
            if m.justification != ParagraphJustification::Center
                && rows_fit_model(rows, start, end, m)
            {
                return Some(ModelRef::Model(i));
            }
        }
        None
    }

    /// `ParagraphTheory::IndexOf` (paragraphs.cpp:1320).
    pub fn index_of(&self, model: ModelRef) -> i32 {
        match model {
            ModelRef::Model(i) if i < self.models.len() && self.models[i].is_some() => i as i32,
            _ => -1,
        }
    }
}

/// `TextSupportsBreak` (paragraphs.cpp:1721): the text itself suggests a break —
/// the previous line ends an idea and the next starts one, on the side the text
/// reads from.
pub fn text_supports_break(before: &RowScratchRegisters, after: &RowScratchRegisters) -> bool {
    if before.ri.ltr {
        before.ri.rword_likely_ends_idea && after.ri.lword_likely_starts_idea
    } else {
        before.ri.lword_likely_ends_idea && after.ri.rword_likely_starts_idea
    }
}

/// `LikelyParagraphStart` (paragraphs.cpp:1729): the first word would have
/// fitted on the line before, and the text supports the break.
pub fn likely_paragraph_start(
    before: &RowScratchRegisters,
    after: &RowScratchRegisters,
    justification: ParagraphJustification,
) -> bool {
    before.ri.num_words == 0
        || (first_word_would_have_fit_with(before, after, justification)
            && text_supports_break(before, after))
}

/// `UpdateRange` (ccutil/helpers.h): widen the range to include the value.
fn update_range(value: i32, min: &mut i32, max: &mut i32) {
    if value < *min {
        *min = value;
    }
    if value > *max {
        *max = value;
    }
}

/// `InternalParagraphModelByOutline` (paragraphs.cpp:1741): work out what sort
/// of model would fit the rows as a single paragraph, from the outlines of
/// their whitespace. Returns the model and whether the rows could be a
/// consistent start to a paragraph.
pub fn internal_paragraph_model_by_outline(
    rows: &[RowScratchRegisters],
    start: usize,
    end: usize,
    tolerance: i32,
) -> (crate::ccstruct::ocrpara::ParagraphModel, bool) {
    use crate::ccstruct::ocrpara::ParagraphModel;
    use ParagraphJustification::*;
    let mut ltr_line_count = 0;
    for row in rows.iter().take(end).skip(start) {
        ltr_line_count += i32::from(row.ri.ltr);
    }
    let ltr = ltr_line_count >= (end - start) as i32 / 2;
    if start >= end || end > rows.len() {
        return (ParagraphModel::default(), true);
    }
    // The caller must only pass a region with a common margin on each side.
    let lmargin = rows[start].lmargin;
    let rmargin = rows[start].rmargin;
    let mut lmin = rows[start + 1].lindent;
    let mut lmax = lmin;
    let mut rmin = rows[start + 1].rindent;
    let mut rmax = rmin;
    let mut cmin = 0;
    let mut cmax = 0;
    for row in rows.iter().take(end).skip(start + 1) {
        if row.lmargin != lmargin || row.rmargin != rmargin {
            // Margins don't match: a software error in the C++.
            return (ParagraphModel::default(), false);
        }
        update_range(row.lindent, &mut lmin, &mut lmax);
        update_range(row.rindent, &mut rmin, &mut rmax);
        update_range(row.rindent - row.lindent, &mut cmin, &mut cmax);
    }
    let ldiff = lmax - lmin;
    let rdiff = rmax - rmin;
    let cdiff = cmax - cmin;
    if rdiff > tolerance && ldiff > tolerance {
        if cdiff < tolerance * 2 {
            if (end - start) < 3 {
                return (ParagraphModel::default(), true);
            }
            return (ParagraphModel::new(Center, 0, 0, 0, tolerance), true);
        }
        return (ParagraphModel::default(), false);
    }
    if (end - start) < 3 {
        // Do not return a model for a two-line paragraph.
        return (ParagraphModel::default(), true);
    }
    // These keep the code from claiming a left alignment when the body's left
    // variance is too large.
    let body_admits_left_alignment = ldiff < tolerance;
    let body_admits_right_alignment = rdiff < tolerance;
    let left_model = ParagraphModel::new(
        Left,
        lmargin,
        rows[start].lindent,
        (lmin + lmax) / 2,
        tolerance,
    );
    let right_model = ParagraphModel::new(
        Right,
        rmargin,
        rows[start].rindent,
        (rmin + rmax) / 2,
        tolerance,
    );
    // These keep an indent from being on the "wrong side" for the first line.
    let text_admits_left_alignment = ltr || left_model.is_flush();
    let text_admits_right_alignment = !ltr || right_model.is_flush();
    // At least one edge varies by less than the tolerance. If the other is
    // obviously ragged it cannot be the one that is aligned to.
    if tolerance < rdiff {
        if body_admits_left_alignment && text_admits_left_alignment {
            return (left_model, true);
        }
        return (ParagraphModel::default(), false);
    }
    if tolerance < ldiff {
        if body_admits_right_alignment && text_admits_right_alignment {
            return (right_model, true);
        }
        return (ParagraphModel::default(), false);
    }
    // Neither side of the body varies much: the first line jutting out on one
    // side points at the alignment.
    let first_left = rows[start].lindent;
    let first_right = rows[start].rindent;
    if ltr && body_admits_left_alignment && (first_left < lmin || first_left > lmax) {
        return (left_model, true);
    }
    if !ltr && body_admits_right_alignment && (first_right < rmin || first_right > rmax) {
        return (right_model, true);
    }
    (ParagraphModel::default(), false)
}

/// `ParagraphModelByOutline` (paragraphs.cpp:1845): the model for the rows, with
/// the consistency answer dropped.
pub fn paragraph_model_by_outline(
    rows: &[RowScratchRegisters],
    start: usize,
    end: usize,
    tolerance: i32,
) -> crate::ccstruct::ocrpara::ParagraphModel {
    internal_paragraph_model_by_outline(rows, start, end, tolerance).0
}

/// `MarkStrongEvidence` (paragraphs.cpp:1886): mark the rows that are
/// exceptionally clear as body lines or as the start of a paragraph.
pub fn mark_strong_evidence(rows: &mut [RowScratchRegisters], row_start: usize, row_end: usize) {
    // Patently obvious body text: no idea starts here and the first word would
    // not have fitted above.
    for i in (row_start + 1)..row_end {
        let typical_justification = if rows[i - 1].ri.ltr {
            ParagraphJustification::Left
        } else {
            ParagraphJustification::Right
        };
        let (prev, curr) = (&rows[i - 1], &rows[i]);
        if !curr.ri.rword_likely_starts_idea
            && !curr.ri.lword_likely_starts_idea
            && !first_word_would_have_fit_with(prev, curr, typical_justification)
        {
            rows[i].set_body_line();
        }
    }
    if row_start + 1 >= row_end {
        return;
    }
    // Patently obvious paragraph starts. The first word fitting on the line
    // before is a strong signal, but on its own it would mark lineated text
    // (poetry, source code) and centred headings, so the line must also run
    // right to the block's edge.
    // First row:
    {
        let j = if rows[row_start].ri.ltr {
            ParagraphJustification::Left
        } else {
            ParagraphJustification::Right
        };
        let (curr, next) = (&rows[row_start], &rows[row_start + 1]);
        if curr.get_line_type() == LineType::Unknown
            && !first_word_would_have_fit_with(curr, next, j)
            && (curr.ri.lword_likely_starts_idea || curr.ri.rword_likely_starts_idea)
        {
            rows[row_start].set_start_line();
        }
    }
    // Middle rows.
    for i in (row_start + 1)..(row_end - 1) {
        let j = if rows[i].ri.ltr {
            ParagraphJustification::Left
        } else {
            ParagraphJustification::Right
        };
        let satisfies = {
            let (curr, next) = (&rows[i], &rows[i + 1]);
            curr.get_line_type() == LineType::Unknown
                && !first_word_would_have_fit_with(curr, next, j)
                && likely_paragraph_start(&rows[i - 1], curr, j)
        };
        if satisfies {
            rows[i].set_start_line();
        }
    }
    // Last row. The short circuit above means there are at least two lines.
    {
        let i = row_end - 1;
        let j = if rows[i].ri.ltr {
            ParagraphJustification::Left
        } else {
            ParagraphJustification::Right
        };
        let satisfies = {
            // Note the C++ compares the last row with itself here.
            let curr = &rows[i];
            curr.get_line_type() == LineType::Unknown
                && !first_word_would_have_fit_with(curr, curr, j)
                && likely_paragraph_start(&rows[i - 1], curr, j)
        };
        if satisfies {
            rows[i].set_start_line();
        }
    }
}

/// `ModelStrongEvidence` (paragraphs.cpp:1948): look for a start line followed
/// by body lines and make a model for the run when it seems coherent.
pub fn model_strong_evidence(
    rows: &mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    allow_flush_models: bool,
    theory: &mut ParagraphTheory,
) {
    if row_end < row_start + 2 || row_end > rows.len() {
        return;
    }
    let mut start = row_start;
    while start < row_end {
        while start < row_end && rows[start].get_line_type() != LineType::Start {
            start += 1;
        }
        if start >= row_end - 1 {
            break;
        }
        let tolerance = epsilon(rows[start + 1].ri.average_interword_space);
        let mut end = start;
        let mut last_model = crate::ccstruct::ocrpara::ParagraphModel::default();
        let mut next_consistent;
        loop {
            end += 1;
            // If [row, end + 1) is not consistent, model [row, end).
            if end < row_end - 1 {
                let lt = rows[end].get_line_type();
                next_consistent = lt == LineType::Body
                    || (lt == LineType::Unknown
                        && !first_word_would_have_fit(&rows[end - 1], &rows[end]));
            } else {
                next_consistent = false;
            }
            if next_consistent {
                // The candidate model for the longer run, and whether the run
                // still looks like a consistent paragraph start. The C++ passes
                // `consistent` by pointer into the call, so the callee's verdict
                // *replaces* `next_consistent`; discarding it lets the run grow
                // past the point the C++ stops.
                let (next_model, consistent) =
                    internal_paragraph_model_by_outline(rows, start, end + 1, tolerance);
                next_consistent = consistent;
                if (rows[start].ri.ltr
                    && last_model.justification == ParagraphJustification::Left
                    && next_model.justification != ParagraphJustification::Left)
                    || (!rows[start].ri.ltr
                        && last_model.justification == ParagraphJustification::Right
                        && next_model.justification != ParagraphJustification::Right)
                {
                    next_consistent = false;
                }
                last_model = next_model;
            }
            if !next_consistent || end >= row_end {
                break;
            }
        }
        // [start, end) looked like a single paragraph. Model it if we can.
        if end > start + 1 {
            let mut model = None;
            let new_model = paragraph_model_by_outline(
                rows,
                start,
                end,
                epsilon(interword_space(rows, start, end)),
            );
            if new_model.justification == ParagraphJustification::Unknown {
                // Could not create a good model, oh well.
            } else if new_model.is_flush() {
                if end == start + 2 {
                    // Very likely two paragraph starts in a row.
                    end = start + 1;
                } else if start == row_start {
                    // Mark this as a crown.
                    model = Some(if new_model.justification == ParagraphJustification::Left {
                        ModelRef::CrownLeft
                    } else {
                        ModelRef::CrownRight
                    });
                } else if allow_flush_models {
                    model = Some(theory.add_model(&new_model));
                }
            } else {
                model = Some(theory.add_model(&new_model));
            }
            if let Some(m) = model {
                rows[start].add_start_line(m);
                for row in rows.iter_mut().take(end).skip(start + 1) {
                    row.add_body_line(m);
                }
            }
        }
        start = end;
    }
}

/// `StrongEvidenceClassify` (paragraphs.cpp:2040): clear the hypotheses over the
/// run, mark the strong evidence, model it, then smear the models over the
/// surrounding text.
pub fn strong_evidence_classify(
    rows: &mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    theory: &mut ParagraphTheory,
) {
    if row_end < row_start + 2 || row_end > rows.len() {
        return;
    }
    recompute_margins_and_clear_hypotheses(rows, row_start, row_end, 10);
    mark_strong_evidence(rows, row_start, row_end);
    model_strong_evidence(rows, row_start, row_end, false, theory);
    // Some rows are now marked up as paragraphs with model numbers and others
    // as a bare start/body line; smear the good hypotheses over the rest
    // (paragraphs.cpp:2065). Omitting this leaves the tail of a paragraph
    // unmarked, so it is handed a paragraph of its own later.
    let mut smearer = ParagraphModelSmearer::new(rows, row_start, row_end, theory);
    smearer.smear();
}

/// `ParagraphModelSmearer` (paragraphs_internal.h:239): smears the models found
/// by the strong-evidence pass over the rows that were left unmarked — the
/// mostly end-of-paragraph lines that are too short to be confident about but
/// which fit the models perfectly.
pub struct ParagraphModelSmearer<'a> {
    theory: &'a mut ParagraphTheory,
    rows: &'a mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    /// `open_models_` corresponds to rows[start - 1, end] — the models still
    /// open at each row.
    open_models: Vec<Vec<ModelRef>>,
}

impl<'a> ParagraphModelSmearer<'a> {
    /// `ParagraphModelSmearer::ParagraphModelSmearer` (paragraphs.cpp:1364).
    pub fn new(
        rows: &'a mut [RowScratchRegisters],
        row_start: usize,
        row_end: usize,
        theory: &'a mut ParagraphTheory,
    ) -> Self {
        let (row_start, row_end) = if row_end < row_start + 2 || row_end > rows.len() {
            (0, 0)
        } else {
            (row_start, row_end)
        };
        let span = row_end.saturating_sub(row_start) + 2;
        ParagraphModelSmearer {
            theory,
            rows,
            row_start,
            row_end,
            open_models: vec![Vec::new(); span],
        }
    }

    /// `OpenModels` (paragraphs_internal.h:257): the models open at the row.
    /// The list covers rows start - 1 onward, so the first index is row start
    /// minus one.
    fn open_models_at(&self, row: usize) -> &Vec<ModelRef> {
        &self.open_models[row - self.row_start + 1]
    }

    /// `ParagraphModelSmearer::CalculateOpenModels` (paragraphs.cpp:1379).
    fn calculate_open_models(&mut self, row_start: usize, row_end: usize) {
        let row_start = row_start.max(self.row_start);
        let row_end = row_end.min(self.row_end);
        let first = if row_start > 0 {
            row_start - 1
        } else {
            row_start
        };
        let mut row = first;
        while row < row_end {
            if self.rows[row].ri.num_words == 0 {
                self.open_models[row + 1 - self.row_start + 1].clear();
            } else {
                // The models open here, plus this row's own start hypotheses.
                let mut opened: Vec<ModelRef> = self.open_models[row + 1 - self.row_start].clone();
                self.rows[row].start_hypotheses(&mut opened);
                // Which survive the transition to the next row?
                let mut still_open: Vec<ModelRef> = Vec::new();
                for m in &opened {
                    if let ModelRef::Model(i) = m {
                        if let Some(model) =
                            self.theory.models().find(|(j, _)| j == i).map(|(_, m)| *m)
                        {
                            if valid_first_line(self.rows, row, &model)
                                || valid_body_line(self.rows, row, &model)
                            {
                                push_back_new(&mut still_open, *m);
                            }
                        }
                    }
                }
                self.open_models[row + 1 - self.row_start + 1] = still_open;
            }
            row += 1;
        }
    }

    /// `ParagraphModelSmearer::Smear` (paragraphs.cpp:1411).
    pub fn smear(&mut self) {
        self.calculate_open_models(self.row_start, self.row_end);
        let (row_start, row_end) = (self.row_start, self.row_end);
        for i in row_start..row_end {
            if self.rows[i].ri.num_words == 0 {
                continue;
            }
            // Step one: are the open models left, right or both aligned?
            let mut left_align_open = false;
            let mut right_align_open = false;
            for m in self.open_models_at(i) {
                let just = match m {
                    ModelRef::Model(j) => self
                        .theory
                        .models()
                        .find(|(k, _)| k == j)
                        .map(|(_, m)| m.justification)
                        .unwrap_or(ParagraphJustification::Unknown),
                    _ => ParagraphJustification::Unknown,
                };
                match just {
                    ParagraphJustification::Left => left_align_open = true,
                    ParagraphJustification::Right => right_align_open = true,
                    _ => {
                        left_align_open = true;
                        right_align_open = true;
                    }
                }
            }
            // Step two: does this row look like the start of a paragraph?
            let likely_start = if i == 0 {
                true
            } else if (left_align_open && right_align_open)
                || (!left_align_open && !right_align_open)
            {
                likely_paragraph_start(
                    &self.rows[i - 1],
                    &self.rows[i],
                    ParagraphJustification::Left,
                ) || likely_paragraph_start(
                    &self.rows[i - 1],
                    &self.rows[i],
                    ParagraphJustification::Right,
                )
            } else if left_align_open {
                likely_paragraph_start(
                    &self.rows[i - 1],
                    &self.rows[i],
                    ParagraphJustification::Left,
                )
            } else {
                likely_paragraph_start(
                    &self.rows[i - 1],
                    &self.rows[i],
                    ParagraphJustification::Right,
                )
            };
            // Step three: mark up the hypotheses the open models justify.
            if likely_start {
                let open = self.open_models_at(i).clone();
                for m in open {
                    if let ModelRef::Model(j) = m {
                        if let Some(model) =
                            self.theory.models().find(|(k, _)| *k == j).map(|(_, m)| *m)
                        {
                            if valid_first_line(self.rows, i, &model) {
                                self.rows[i].add_start_line(m);
                            }
                        }
                    }
                }
            } else {
                let mut last_line_models: Vec<ModelRef> = Vec::new();
                if i > 0 {
                    self.rows[i - 1].strong_hypotheses(&mut last_line_models);
                } else {
                    self.theory.non_centered_models(&mut last_line_models);
                }
                for m in last_line_models {
                    if let ModelRef::Model(j) = m {
                        if let Some(model) =
                            self.theory.models().find(|(k, _)| *k == j).map(|(_, m)| *m)
                        {
                            if valid_body_line(self.rows, i, &model) {
                                self.rows[i].add_body_line(m);
                            }
                        }
                    }
                }
            }
            // Step four: still unsure — try every model in the theory as a start.
            if self.rows[i].get_line_type() == LineType::Unknown
                || (self.rows[i].get_line_type() == LineType::Start
                    && self.rows[i].unique_start_hypothesis().is_none())
            {
                let mut all_models: Vec<ModelRef> = Vec::new();
                self.theory.non_centered_models(&mut all_models);
                for m in all_models {
                    if let ModelRef::Model(j) = m {
                        if let Some(model) =
                            self.theory.models().find(|(k, _)| *k == j).map(|(_, m)| *m)
                        {
                            if valid_first_line(self.rows, i, &model) {
                                self.rows[i].add_start_line(m);
                            }
                        }
                    }
                }
            }
            // Step five: the hypotheses changed, so the open models after this
            // row must be recalculated.
            if self.rows[i].get_line_type() != LineType::Unknown {
                self.calculate_open_models(i + 1, self.row_end);
            }
        }
    }
}

/// `SeparateSimpleLeaderLines` (paragraphs.cpp:2069): three lines in a row that
/// all carry leader dots are almost certainly a table of contents, so the
/// middle one gets a paragraph of its own.
pub fn separate_simple_leader_lines(
    rows: &mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    theory: &mut ParagraphTheory,
) {
    for i in (row_start + 1)..row_end.saturating_sub(1) {
        if rows[i - 1].ri.has_leaders && rows[i].ri.has_leaders && rows[i + 1].ri.has_leaders {
            let model = theory.add_model(&crate::ccstruct::ocrpara::ParagraphModel::new(
                ParagraphJustification::Unknown,
                0,
                0,
                0,
                0,
            ));
            rows[i].add_start_line(model);
        }
    }
}

/// `RowIsStranded` (paragraphs.cpp:2180): whether the row's evidence is too
/// weak because of its context — two start lines in a row whose paragraph type
/// does not continue are stranded, as is a line surrounded by lines of unknown
/// type.
pub fn row_is_stranded(rows: &[RowScratchRegisters], row: usize) -> bool {
    let mut row_models: Vec<ModelRef> = Vec::new();
    rows[row].strong_hypotheses(&mut row_models);
    for row_model in row_models {
        let mut all_starts = rows[row].get_line_type();
        let mut run_length = 1;
        let mut continues = true;
        let mut i = row;
        while i > 0 && continues {
            i -= 1;
            match rows[i].get_line_type_of(Some(row_model)) {
                LineType::Start => run_length += 1,
                LineType::Multiple | LineType::Body => {
                    run_length += 1;
                    all_starts = LineType::Body;
                }
                _ => continues = false,
            }
        }
        continues = true;
        let mut i = row + 1;
        while i < rows.len() && continues {
            match rows[i].get_line_type_of(Some(row_model)) {
                LineType::Start => run_length += 1,
                LineType::Multiple | LineType::Body => {
                    run_length += 1;
                    all_starts = LineType::Body;
                }
                _ => continues = false,
            }
            i += 1;
        }
        if run_length > 2 || (!all_starts.eq(&LineType::Start) && run_length > 1) {
            return false;
        }
    }
    true
}

/// `Interval` (paragraphs.cpp:2163): an inclusive run of rows needing attention.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub begin: usize,
    pub end: usize,
}

/// `LeftoverSegments` (paragraphs.cpp:2236): gather the runs that need better
/// classification — rows with no hypotheses at all, crown paragraphs not
/// followed by a modelled line, and stranded rows. The intervals come back
/// half-open.
pub fn leftover_segments(
    rows: &[RowScratchRegisters],
    row_start: usize,
    row_end: usize,
) -> Vec<Interval> {
    let mut to_fix: Vec<Interval> = Vec::new();
    for i in row_start..row_end {
        let mut needs_fixing = false;
        let mut models: Vec<ModelRef> = Vec::new();
        let mut models_w_crowns: Vec<ModelRef> = Vec::new();
        rows[i].strong_hypotheses(&mut models);
        rows[i].non_null_hypotheses(&mut models_w_crowns);
        if models.is_empty() && !models_w_crowns.is_empty() {
            // A crown paragraph: is it followed by a modelled line?
            for later in rows.iter().skip(i + 1) {
                let mut end_models: Vec<ModelRef> = Vec::new();
                let mut strong_end_models: Vec<ModelRef> = Vec::new();
                later.non_null_hypotheses(&mut end_models);
                later.strong_hypotheses(&mut strong_end_models);
                if end_models.is_empty() {
                    needs_fixing = true;
                    break;
                } else if !strong_end_models.is_empty() {
                    needs_fixing = false;
                    break;
                }
            }
        } else if models.is_empty() && rows[i].ri.num_words > 0 {
            // No models at all.
            needs_fixing = true;
        }
        if !needs_fixing && !models.is_empty() {
            needs_fixing = row_is_stranded(rows, i);
        }
        if needs_fixing {
            if let Some(last) = to_fix.last_mut() {
                if last.end + 1 == i {
                    last.end = i;
                    continue;
                }
            }
            to_fix.push(Interval { begin: i, end: i });
        }
    }
    // The C++ builds inclusive intervals and opens them up at the end.
    for interval in to_fix.iter_mut() {
        interval.end += 1;
    }
    to_fix
}

/// `ConvertHypothesizedModelRunsToParagraphs` (paragraphs.cpp:2083): turn the
/// unique hypotheses of the rows into paragraphs, walking back through each
/// body run to its start line. Crown paragraphs take the model of a later
/// paragraph that fits, or get one made for them.
pub fn convert_hypothesized_model_runs_to_paragraphs(
    rows: &mut [RowScratchRegisters],
    row_owners: &mut [Option<usize>],
    paras: &mut Vec<crate::ccstruct::ocrpara::Para>,
    theory: &mut ParagraphTheory,
) {
    let mut end = rows.len();
    while end > 0 {
        let mut start = end - 1;
        let mut model: Option<ModelRef> = None;
        let mut single_line_paragraph = false;
        let mut models: Vec<ModelRef> = Vec::new();
        rows[start].non_null_hypotheses(&mut models);
        if !models.is_empty() {
            model = Some(models[0]);
            if rows[start].get_line_type_of(model) != LineType::Body {
                single_line_paragraph = true;
            }
        }
        if model.is_some() && !single_line_paragraph {
            // Walk back for more body lines, then the start line.
            while start > 0 {
                start -= 1;
                if rows[start].get_line_type_of(model) != LineType::Body {
                    break;
                }
            }
            if rows[start].get_line_type_of(model) != LineType::Start {
                model = None;
            }
        }
        let Some(model) = model else {
            end = start;
            continue;
        };
        // rows[start, end) should be a paragraph.
        let mut para = crate::ccstruct::ocrpara::Para::default();
        let mut model = model;
        if model == ModelRef::CrownLeft || model == ModelRef::CrownRight {
            para.is_very_first_or_continuation = true;
            // A crown paragraph: use an existing model that fits, else make one.
            for owner in row_owners.iter().skip(end).flatten() {
                {
                    let owner = *owner;
                    let owner_model = paras[owner].model;
                    if let Some(m) = owner_model {
                        if valid_body_line(rows, start, &m)
                            && (start == 0 || valid_first_line(rows, start, &m))
                        {
                            model = if m.justification == ParagraphJustification::Right {
                                ModelRef::CrownRight
                            } else {
                                ModelRef::CrownLeft
                            };
                            break;
                        }
                    }
                }
            }
            if model == ModelRef::CrownLeft {
                model = theory.add_model(&crate::ccstruct::ocrpara::ParagraphModel::new(
                    ParagraphJustification::Left,
                    rows[start].lmargin + rows[start].lindent,
                    0,
                    0,
                    epsilon(rows[start].ri.average_interword_space),
                ));
            } else if model == ModelRef::CrownRight {
                model = theory.add_model(&crate::ccstruct::ocrpara::ParagraphModel::new(
                    ParagraphJustification::Right,
                    rows[start].rmargin + rows[start].rindent,
                    0,
                    0,
                    epsilon(rows[start].ri.average_interword_space),
                ));
            }
        }
        rows[start].hypotheses.clear();
        rows[start].add_start_line(model);
        for row in rows.iter_mut().take(end).skip(start + 1) {
            row.hypotheses.clear();
            row.add_body_line(model);
        }
        let model_obj = match model {
            ModelRef::Model(i) => theory.models().find(|(j, _)| *j == i).map(|(_, m)| *m),
            _ => None,
        };
        para.model = model_obj;
        para.has_drop_cap = rows[start].ri.has_drop_cap;
        let is_right = model_obj.map(|m| m.justification) == Some(ParagraphJustification::Right);
        para.is_list_item = if is_right {
            rows[start].ri.rword_indicates_list_item
        } else {
            rows[start].ri.lword_indicates_list_item
        };
        paras.push(para);
        let index = paras.len() - 1;
        for owner in row_owners.iter_mut().take(end).skip(start) {
            *owner = Some(index);
        }
        end = start;
    }
}

/// `CanonicalizeDetectionResults` (paragraphs.cpp:2287): give every row that
/// has no paragraph one of its own (shared with its neighbours when the run is
/// unbroken), and list the paragraphs in order.
pub fn canonicalize_detection_results(
    row_owners: &mut [Option<usize>],
    paras: &mut Vec<crate::ccstruct::ocrpara::Para>,
) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    let mut formerly_null: Option<usize> = None;
    for i in 0..row_owners.len() {
        if row_owners[i].is_none() {
            if i == 0 || row_owners[i - 1] != formerly_null {
                paras.push(crate::ccstruct::ocrpara::Para::default());
                let index = paras.len() - 1;
                row_owners[i] = Some(index);
                formerly_null = Some(index);
            } else {
                row_owners[i] = formerly_null;
                continue;
            }
        } else if i > 0 && row_owners[i - 1] == row_owners[i] {
            continue;
        }
        out.push(row_owners[i].unwrap());
    }
    out
}

/// `DiscardUnusedModels` (paragraphs.cpp:1511): find the models actually used
/// and drop the rest.
fn discard_unused_models(rows: &[RowScratchRegisters], theory: &mut ParagraphTheory) {
    let mut used_models: Vec<ModelRef> = Vec::new();
    for row in rows {
        row.strong_hypotheses(&mut used_models);
    }
    theory.discard_unused_models(&used_models);
}

/// The model a reference names, if it is a live one.
fn model_of(
    theory: &ParagraphTheory,
    model: Option<ModelRef>,
) -> Option<crate::ccstruct::ocrpara::ParagraphModel> {
    match model {
        Some(ModelRef::Model(i)) => theory.models().find(|(j, _)| *j == i).map(|(_, m)| *m),
        _ => None,
    }
}

/// `DowngradeWeakestToCrowns` (paragraphs.cpp:1544): forget the flush models
/// unless two or more paragraphs in a row agree with them, turning the weakest
/// evidence into crown paragraphs.
pub fn downgrade_weakest_to_crowns(theory: &mut ParagraphTheory, rows: &mut [RowScratchRegisters]) {
    // The C++ walks `start` back past row 0 to -1, and the `start >= 0` test
    // below distinguishes "walked off the front" from "stopped at row 0". The
    // port must keep that signed walk: with an unsigned `start` the walk stops
    // at 0 instead of -1, the `start >= 0` guard then passes where the C++
    // skips, and `start` comes out one row too high — so `end = start` failed
    // to make progress and the outer loop spun forever.
    let mut end = rows.len() as isize;
    while end > 0 {
        // Search back for a body line of a unique type.
        let mut model: Option<ModelRef> = None;
        while end > 0 {
            model = rows[(end - 1) as usize].unique_body_hypothesis();
            if model.is_some() {
                break;
            }
            end -= 1;
        }
        if end == 0 {
            break;
        }
        let mut start = end - 1;
        while start >= 0 && rows[start as usize].unique_body_hypothesis() == model {
            start -= 1; // walk back to the first line that is not the same body type.
        }
        if start >= 0
            && rows[start as usize].unique_start_hypothesis() == model
            && strong_model(model)
            && model_of(theory, model).is_some_and(|m| {
                crate::ccstruct::ocrpara::nearly_equal(m.first_indent, m.body_indent, m.tolerance)
            })
        {
            start -= 1;
        }
        start += 1;
        // Now rows[start, end) is a sequence of unique body hypotheses of model.
        let strong = strong_model(model);
        let model_obj = model_of(theory, model);
        if strong && model_obj.is_some_and(|m| m.justification == ParagraphJustification::Center) {
            end = start;
            continue;
        }
        if !strong {
            while start > 0
                && crown_compatible(rows, (start - 1) as usize, start as usize, model.unwrap())
            {
                start -= 1;
            }
        }
        if start == 0
            || !strong
            || (strong
                && model_obj.is_some_and(|m| !valid_first_line(rows, (start - 1) as usize, &m)))
        {
            // Crown the run.
            let crown_model = if strong {
                if model_obj.is_some_and(|m| m.justification == ParagraphJustification::Left) {
                    Some(ModelRef::CrownLeft)
                } else {
                    Some(ModelRef::CrownRight)
                }
            } else {
                model
            };
            if let Some(crown_model) = crown_model {
                let s = start as usize;
                rows[s].hypotheses.clear();
                rows[s].add_start_line(crown_model);
                for row in rows.iter_mut().take(end as usize).skip(s + 1) {
                    row.hypotheses.clear();
                    row.add_body_line(crown_model);
                }
            }
        }
        end = start;
    }
    discard_unused_models(rows, theory);
}

/// `Cluster` (paragraphs.cpp:702): a tab stop — where the lines cluster, and
/// how many there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cluster {
    pub center: i32,
    pub count: i32,
}

/// `SimpleClusterer` (paragraphs.cpp:710): groups values that are within the
/// cluster width of each other, reporting each group's midpoint and size.
#[derive(Clone, Debug, Default)]
pub struct SimpleClusterer {
    max_cluster_width: i32,
    values: Vec<i32>,
}

impl SimpleClusterer {
    pub fn new(max_cluster_width: i32) -> Self {
        SimpleClusterer {
            max_cluster_width,
            values: Vec::new(),
        }
    }

    /// `SimpleClusterer::Add` (paragraphs.cpp:713).
    pub fn add(&mut self, value: i32) {
        self.values.push(value);
    }

    pub fn size(&self) -> usize {
        self.values.len()
    }

    /// `SimpleClusterer::GetClusters` (paragraphs.cpp:737): sort the values and
    /// take each run that lies within the cluster width as one tab stop, centred
    /// on the midpoint of the run.
    pub fn get_clusters(&mut self) -> Vec<Cluster> {
        let mut clusters: Vec<Cluster> = Vec::new();
        self.values.sort_unstable();
        let mut i = 0usize;
        while i < self.values.len() {
            let orig_i = i;
            let lo = self.values[i];
            let mut hi = lo;
            i += 1;
            while i < self.values.len() && self.values[i] <= lo + self.max_cluster_width {
                hi = self.values[i];
                i += 1;
            }
            clusters.push(Cluster {
                center: (hi + lo) / 2,
                count: (i - orig_i) as i32,
            });
        }
        clusters
    }
}

/// `ClosestCluster` (paragraphs.cpp:727): the index of the cluster nearest the
/// value.
pub fn closest_cluster(clusters: &[Cluster], value: i32) -> usize {
    let mut best_index = 0usize;
    for i in 0..clusters.len() {
        if (value - clusters[i].center).abs() < (value - clusters[best_index].center).abs() {
            best_index = i;
        }
    }
    best_index
}

/// `CalculateTabStops` (paragraphs.cpp:753): the left and right indent tab
/// stops seen in the rows, with the stray lines (whose indents are rare on both
/// sides) left out — unless one side turns out to be so ragged that they matter,
/// or one side has an extra rare stop to prune.
pub fn calculate_tab_stops(
    rows: &[RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    tolerance: i32,
) -> (Vec<Cluster>, Vec<Cluster>) {
    if start_end_invalid(rows, row_start, row_end, 1) {
        return (Vec::new(), Vec::new());
    }
    // First pass: toss every indent into a clusterer.
    let mut initial_lefts = SimpleClusterer::new(tolerance);
    let mut initial_rights = SimpleClusterer::new(tolerance);
    for row in rows.iter().take(row_end).skip(row_start) {
        initial_lefts.add(row.lindent);
        initial_rights.add(row.rindent);
    }
    let initial_left_tabs = initial_lefts.get_clusters();
    let initial_right_tabs = initial_rights.get_clusters();

    // Second pass: cluster only the lines that are not stray, i.e. whose start
    // or end tab stop is a frequent one.
    let mut lefts = SimpleClusterer::new(tolerance);
    let mut rights = SimpleClusterer::new(tolerance);
    let mut infrequent_enough_to_ignore = 0;
    if row_end - row_start >= 8 {
        infrequent_enough_to_ignore = 1;
    }
    if row_end - row_start >= 20 {
        infrequent_enough_to_ignore = 2;
    }
    for row in rows.iter().take(row_end).skip(row_start) {
        let lidx = closest_cluster(&initial_left_tabs, row.lindent);
        let ridx = closest_cluster(&initial_right_tabs, row.rindent);
        if initial_left_tabs[lidx].count > infrequent_enough_to_ignore
            || initial_right_tabs[ridx].count > infrequent_enough_to_ignore
        {
            lefts.add(row.lindent);
            rights.add(row.rindent);
        }
    }
    let mut left_tabs = lefts.get_clusters();
    let mut right_tabs = rights.get_clusters();

    // If one side is really ragged and the other has only one tab stop, those
    // "insignificant outliers" are probably important: add them back.
    if (left_tabs.len() == 1 && right_tabs.len() >= 4)
        || (right_tabs.len() == 1 && left_tabs.len() >= 4)
    {
        for row in rows.iter().take(row_end).skip(row_start) {
            let lidx = closest_cluster(&initial_left_tabs, row.lindent);
            let ridx = closest_cluster(&initial_right_tabs, row.rindent);
            if !(initial_left_tabs[lidx].count > infrequent_enough_to_ignore
                || initial_right_tabs[ridx].count > infrequent_enough_to_ignore)
            {
                lefts.add(row.lindent);
                rights.add(row.rindent);
            }
        }
    }
    left_tabs = lefts.get_clusters();
    right_tabs = rights.get_clusters();

    // If one side looks like a two-indent aligned side and the other clearly is
    // not, prune the least frequent stop from that side.
    if left_tabs.len() == 3 && right_tabs.len() >= 4 {
        let mut to_prune = -1i32;
        for i in (0..left_tabs.len()).rev() {
            if to_prune < 0 || left_tabs[i].count < left_tabs[to_prune as usize].count {
                to_prune = i as i32;
            }
        }
        if to_prune >= 0 && left_tabs[to_prune as usize].count <= infrequent_enough_to_ignore {
            left_tabs.remove(to_prune as usize);
        }
    }
    if right_tabs.len() == 3 && left_tabs.len() >= 4 {
        let mut to_prune = -1i32;
        for i in (0..right_tabs.len()).rev() {
            if to_prune < 0 || right_tabs[i].count < right_tabs[to_prune as usize].count {
                to_prune = i as i32;
            }
        }
        if to_prune >= 0 && right_tabs[to_prune as usize].count <= infrequent_enough_to_ignore {
            right_tabs.remove(to_prune as usize);
        }
    }
    (left_tabs, right_tabs)
}

/// `AcceptableRowArgs` (paragraphs.cpp:74): the guard the C++ puts at the top of
/// almost every pass.
fn start_end_invalid(
    rows: &[RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    min_num_rows: usize,
) -> bool {
    row_start >= row_end || row_end > rows.len() || (row_end - row_start) < min_num_rows
}

/// `MarkRowsWithModel` (paragraphs.cpp:868): mark the rows of a run as the
/// model's start or body lines. Where a row could be either, the row after a
/// paragraph end counts as a start: with an `eop_threshold` a short line marks
/// the end (fully justified text), otherwise the first word fitting on the line
/// above does.
pub fn mark_rows_with_model(
    rows: &mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    theory: &ParagraphTheory,
    model: ModelRef,
    eop_threshold: i32,
) {
    if start_end_invalid(rows, row_start, row_end, 0) {
        return;
    }
    let model_obj = match model_of(theory, Some(model)) {
        Some(m) => m,
        None => return,
    };
    for row in row_start..row_end {
        let valid_first = valid_first_line(rows, row, &model_obj);
        let valid_body = valid_body_line(rows, row, &model_obj);
        if valid_first && !valid_body {
            rows[row].add_start_line(model);
        } else if valid_body && !valid_first {
            rows[row].add_body_line(model);
        } else if valid_body && valid_first {
            let mut after_eop = row == row_start;
            if row > row_start {
                if eop_threshold > 0 {
                    if model_obj.justification == ParagraphJustification::Left {
                        after_eop = rows[row - 1].rindent > eop_threshold;
                    } else {
                        after_eop = rows[row - 1].lindent > eop_threshold;
                    }
                } else {
                    after_eop = first_word_would_have_fit_with(
                        &rows[row - 1],
                        &rows[row],
                        model_obj.justification,
                    );
                }
            }
            if after_eop {
                rows[row].add_start_line(model);
            } else {
                rows[row].add_body_line(model);
            }
        }
        // Otherwise the row is stray and nothing is marked.
    }
}

/// `GeometricClassifierState` (paragraphs.cpp:912): what the outline-based
/// classification gathers about a run of rows — the left and right indent tab
/// stops, which way the script reads, and the model it is building.
struct GeometricClassifierState<'a> {
    rows: &'a mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    tolerance: i32,
    ltr: bool,
    left_tabs: Vec<Cluster>,
    right_tabs: Vec<Cluster>,
    just: ParagraphJustification,
    margin: i32,
    first_indent: i32,
    body_indent: i32,
    eop_threshold: i32,
}

impl<'a> GeometricClassifierState<'a> {
    /// `GeometricClassifierState::GeometricClassifierState`
    /// (paragraphs.cpp:913).
    fn new(rows: &'a mut [RowScratchRegisters], row_start: usize, row_end: usize) -> Self {
        let tolerance = interword_space(rows, row_start, row_end);
        let (left_tabs, right_tabs) = calculate_tab_stops(rows, row_start, row_end, tolerance);
        let ltr = rows[row_start].ri.ltr;
        GeometricClassifierState {
            rows,
            row_start,
            row_end,
            tolerance,
            ltr,
            left_tabs,
            right_tabs,
            just: ParagraphJustification::Unknown,
            margin: 0,
            first_indent: 0,
            body_indent: 0,
            eop_threshold: 0,
        }
    }

    /// `AssumeLeftJustification` (paragraphs.cpp:926).
    fn assume_left_justification(&mut self) {
        self.just = ParagraphJustification::Left;
        self.margin = self.rows[self.row_start].lmargin;
    }

    /// `AssumeRightJustification` (paragraphs.cpp:931).
    fn assume_right_justification(&mut self) {
        self.just = ParagraphJustification::Right;
        self.margin = self.rows[self.row_start].rmargin;
    }

    /// `AlignTabs` (paragraphs.cpp:937): the stops the text is aligned to.
    fn align_tabs(&self) -> &Vec<Cluster> {
        if self.just == ParagraphJustification::Right {
            &self.right_tabs
        } else {
            &self.left_tabs
        }
    }

    /// `OffsideTabs` (paragraphs.cpp:949): the stops opposite the aligned ones.
    fn offside_tabs(&self) -> &Vec<Cluster> {
        if self.just == ParagraphJustification::Right {
            &self.left_tabs
        } else {
            &self.right_tabs
        }
    }

    /// `IsFullRow` (paragraphs.cpp:958): the row runs from the leftmost left
    /// stop to the rightmost right stop.
    fn is_full_row(&self, i: usize) -> bool {
        closest_cluster(&self.left_tabs, self.rows[i].lindent) == 0
            && closest_cluster(&self.right_tabs, self.rows[i].rindent) == 0
    }

    /// `AlignsideTabIndex` (paragraphs.cpp:963).
    fn alignside_tab_index(&self, row_idx: usize) -> usize {
        closest_cluster(
            self.align_tabs(),
            self.rows[row_idx].alignside_indent(self.just),
        )
    }

    /// `FirstWordWouldHaveFit` (paragraphs.cpp:969).
    fn first_word_would_have_fit(&self, row_a: usize, row_b: usize) -> bool {
        first_word_would_have_fit_with(&self.rows[row_a], &self.rows[row_b], self.just)
    }

    /// `Model` (paragraphs.cpp:985).
    fn model(&self) -> crate::ccstruct::ocrpara::ParagraphModel {
        crate::ccstruct::ocrpara::ParagraphModel::new(
            self.just,
            self.margin,
            self.first_indent,
            self.body_indent,
            self.tolerance,
        )
    }
}

/// `GeometricClassifyThreeTabStopTextBlock` (paragraphs.cpp:1047): the block has
/// exactly three tab stops in total, so the outline alone says which side the
/// text is aligned to; two stops on that side give a first-line and a body
/// indent, otherwise the block is guessed at from the script direction — and a
/// single short line at the end makes it a crown.
fn three_tab_stop_text_block(s: &mut GeometricClassifierState, theory: &mut ParagraphTheory) {
    let num_rows = s.row_end - s.row_start;
    let mut num_full_rows = 0;
    let mut last_row_full = 0;
    for i in s.row_start..s.row_end {
        if s.is_full_row(i) {
            num_full_rows += 1;
            if i == s.row_end - 1 {
                last_row_full += 1;
            }
        }
    }
    if (num_full_rows as f64) < 0.7 * num_rows as f64 {
        // Not enough full lines to know which lines start paragraphs.
        return;
    }
    s.eop_threshold = 0;
    if s.ltr {
        s.assume_left_justification();
    } else {
        s.assume_right_justification();
    }
    if s.align_tabs().len() == 2 {
        // Case A1 or A2.
        s.first_indent = s.align_tabs()[1].center;
        s.body_indent = s.align_tabs()[0].center;
    } else if num_rows - 1 == num_full_rows - last_row_full {
        // Case B2: the only short line is at the end, so the run is a crown.
        let crown = if s.ltr {
            ModelRef::CrownLeft
        } else {
            ModelRef::CrownRight
        };
        s.rows[s.row_start].add_start_line(crown);
        for row in s.rows.iter_mut().take(s.row_end).skip(s.row_start + 1) {
            row.add_body_line(crown);
        }
        return;
    } else {
        // Case B1.
        s.first_indent = s.align_tabs()[0].center;
        s.body_indent = s.align_tabs()[0].center;
        s.eop_threshold = (s.offside_tabs()[0].center + s.offside_tabs()[1].center) / 2;
    }
    let model = theory.add_model(&s.model());
    let (start, end, eop) = (s.row_start, s.row_end, s.eop_threshold);
    mark_rows_with_model(s.rows, start, end, theory, model, eop);
}

/// `GeometricClassify` (paragraphs.cpp:1138): classify a run of rows from the
/// outline of the text alone, when the textual clues gave nothing.
pub fn geometric_classify(
    rows: &mut [RowScratchRegisters],
    row_start: usize,
    row_end: usize,
    theory: &mut ParagraphTheory,
) {
    if start_end_invalid(rows, row_start, row_end, 4) {
        return;
    }
    recompute_margins_and_clear_hypotheses(rows, row_start, row_end, 10);
    let mut s = GeometricClassifierState::new(rows, row_start, row_end);
    if s.left_tabs.len() > 2 && s.right_tabs.len() > 2 {
        return; // Too much variety for simple outline classification.
    }
    if s.left_tabs.len() <= 1 && s.right_tabs.len() <= 1 {
        return; // Not enough variety for simple outline classification.
    }
    if s.left_tabs.len() + s.right_tabs.len() == 3 {
        three_tab_stop_text_block(&mut s, theory);
        return;
    }
    // One side has at least two tab stops and the other one or two. A side with
    // three or more is assumed to be opposite the aligned one.
    if s.right_tabs.len() > 2 {
        s.assume_left_justification();
    } else if s.left_tabs.len() > 2 {
        s.assume_right_justification();
    } else if s.ltr {
        s.assume_left_justification();
    } else {
        s.assume_right_justification();
    }
    if s.align_tabs().len() == 2 {
        // For each tab stop on the aligned side, how many lines look like
        // paragraph starts?
        let mut firsts = [0i32; 2];
        firsts[s.alignside_tab_index(s.row_start)] += 1;
        let mut jam_packed = true;
        for i in (s.row_start + 1)..s.row_end {
            if s.first_word_would_have_fit(i - 1, i) {
                firsts[s.alignside_tab_index(i)] += 1;
                jam_packed = false;
            }
        }
        // The last line may be the only short one: if the text is jam packed,
        // take its first word as typical and count the other indent instead.
        if jam_packed && s.first_word_would_have_fit(s.row_end - 1, s.row_end - 1) {
            firsts[1 - s.alignside_tab_index(s.row_end - 1)] += 1;
        }
        let percent0firsts = (100 * firsts[0]) / s.align_tabs()[0].count;
        let percent1firsts = (100 * firsts[1]) / s.align_tabs()[1].count;
        if (percent0firsts < 20 && 30 < percent1firsts) || percent0firsts + 30 < percent1firsts {
            s.first_indent = s.align_tabs()[1].center;
            s.body_indent = s.align_tabs()[0].center;
        } else if (percent1firsts < 20 && 30 < percent0firsts)
            || percent1firsts + 30 < percent0firsts
        {
            s.first_indent = s.align_tabs()[0].center;
            s.body_indent = s.align_tabs()[1].center;
        } else {
            // Ambiguous: probably lineated text (poetry).
            return;
        }
    } else {
        // Only one tab stop on the aligned side.
        s.first_indent = s.align_tabs()[0].center;
        s.body_indent = s.align_tabs()[0].center;
    }
    // We have a model: now decide whether the text is fully justified.
    let model = theory.add_model(&s.model());
    s.eop_threshold = (s.offside_tabs()[0].center + s.offside_tabs()[1].center) / 2;
    if s.align_tabs().len() == 2 {
        // Paragraphs with a paragraph-start indent.
        let model_obj = s.model();
        for i in s.row_start..(s.row_end - 1) {
            if valid_first_line(s.rows, i + 1, &model_obj)
                && !crate::ccstruct::ocrpara::nearly_equal(
                    s.offside_tabs()[0].center,
                    s.rows[i].offside_indent(s.just),
                    s.tolerance,
                )
            {
                // A non-end-of-paragraph short line: not fully justified.
                s.eop_threshold = 0;
                break;
            }
        }
    } else {
        // Paragraphs with no paragraph-start indent.
        for i in s.row_start..(s.row_end - 1) {
            if !s.first_word_would_have_fit(i, i + 1)
                && !crate::ccstruct::ocrpara::nearly_equal(
                    s.offside_tabs()[0].center,
                    s.rows[i].offside_indent(s.just),
                    s.tolerance,
                )
            {
                s.eop_threshold = 0;
                break;
            }
        }
    }
    let (start, end, eop) = (s.row_start, s.row_end, s.eop_threshold);
    mark_rows_with_model(s.rows, start, end, theory, model, eop);
}

/// `DetectParagraphs` (paragraphs.cpp:2317): the main entry point. It plants
/// the leader-line paragraphs, classifies the leftover runs by strong evidence
/// and then by outline, downgrades the weakest evidence to crowns, clears what
/// is still unmarked, turns the surviving hypotheses into paragraphs and fills
/// in the rows that never got one.
pub fn detect_paragraphs(
    row_infos: &[RowInfo],
    row_owners: &mut Vec<Option<usize>>,
    paras: &mut Vec<crate::ccstruct::ocrpara::Para>,
    theory: &mut ParagraphTheory,
) {
    row_owners.clear();
    row_owners.resize(row_infos.len(), None);
    let mut rows: Vec<RowScratchRegisters> =
        row_infos.iter().map(RowScratchRegisters::init).collect();
    let num_rows = rows.len();

    // Pass 1: sequences of lines with leader dots are a table of contents, so
    // the middle line of three is a paragraph of its own.
    separate_simple_leader_lines(&mut rows, 0, num_rows, theory);

    let mut leftovers = leftover_segments(&rows, 0, num_rows);
    for leftover in leftovers.clone() {
        // Pass 2a: find the strongly evidenced start lines and model them.
        strong_evidence_classify(&mut rows, leftover.begin, leftover.end, theory);
        // Pass 2b: reprocess the runs that were still not modelled.
        let leftovers2 = leftover_segments(&rows, leftover.begin, leftover.end);
        let pass2a_was_useful = leftovers2.len() > 1
            || (leftovers2.len() == 1
                && (leftovers2[0].begin != 0 || leftovers2[0].end != rows.len()));
        if pass2a_was_useful {
            for leftover2 in leftovers2 {
                strong_evidence_classify(&mut rows, leftover2.begin, leftover2.end, theory);
            }
        }
    }

    // Pass 3: fall back on the outline where the text gave no clue.
    leftovers = leftover_segments(&rows, 0, num_rows);
    for leftover in leftovers {
        geometric_classify(&mut rows, leftover.begin, leftover.end, theory);
    }
    // Undo the flush models with too little evidence behind them.
    downgrade_weakest_to_crowns(theory, &mut rows);

    // Pass 4: clear whatever is still not marked up well.
    leftovers = leftover_segments(&rows, 0, num_rows);
    for leftover in leftovers {
        for row in rows.iter_mut().take(leftover.end).skip(leftover.begin) {
            row.hypotheses.clear();
        }
    }

    // Turn the surviving unique hypothesis runs into paragraphs, and give the
    // rows that never got one a paragraph of their own.
    convert_hypothesized_model_runs_to_paragraphs(&mut rows, row_owners, paras, theory);
    canonicalize_detection_results(row_owners, paras);
}

/// `PageIteratorLevel` (publictypes.h): the levels a reader can walk. The port
/// has no PAGE_RES or WERD_RES, so only the levels the paragraph detection
/// produces are modelled — a block, its paragraphs, and their text lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageIteratorLevel {
    Block,
    Para,
    TextLine,
}

/// The reading order the detection produced: the paragraphs in order, each with
/// the rows it owns. Rows the detection left unowned are dropped, as the C++
/// gives them a paragraph of their own in `CanonicalizeDetectionResults`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ParagraphReadingOrder {
    /// One entry per paragraph, in reading order, holding its row indices.
    pub paragraphs: Vec<Vec<usize>>,
}

impl ParagraphReadingOrder {
    /// Build the reading order from the row owners the detection produced.
    pub fn from_row_owners(row_owners: &[Option<usize>]) -> Self {
        let mut paragraphs: Vec<Vec<usize>> = Vec::new();
        for (row, owner) in row_owners.iter().enumerate() {
            let Some(owner) = owner else {
                continue;
            };
            if paragraphs.len() <= *owner {
                paragraphs.resize_with(*owner + 1, Vec::new);
            }
            paragraphs[*owner].push(row);
        }
        ParagraphReadingOrder { paragraphs }
    }

    /// The rows of a paragraph.
    pub fn rows_of(&self, para: usize) -> &[usize] {
        &self.paragraphs[para]
    }
}

/// A reader in the style of Tesseract's `PageIterator`: it walks the paragraphs
/// or their text lines in reading order, and can be asked whether it stands at
/// the beginning of one level while moving at a finer one.
#[derive(Clone, Debug)]
pub struct ParagraphIterator<'a> {
    order: &'a ParagraphReadingOrder,
    level: PageIteratorLevel,
    para: usize,
    line: usize,
    started: bool,
}

impl<'a> ParagraphIterator<'a> {
    /// A reader over the given level.
    pub fn new(order: &'a ParagraphReadingOrder, level: PageIteratorLevel) -> Self {
        ParagraphIterator {
            order,
            level,
            para: 0,
            line: 0,
            started: false,
        }
    }

    /// The level being walked.
    pub fn level(&self) -> PageIteratorLevel {
        self.level
    }

    /// The paragraph the reader currently stands on.
    pub fn para_index(&self) -> usize {
        self.para
    }

    /// The row the reader currently stands on.
    pub fn line_index(&self) -> usize {
        self.order
            .paragraphs
            .get(self.para)
            .and_then(|rows| rows.get(self.line))
            .copied()
            .unwrap_or(0)
    }

    /// `PageIterator::Empty` for the modelled levels: the level holds nothing.
    pub fn empty(&self, level: PageIteratorLevel) -> bool {
        match level {
            PageIteratorLevel::Block | PageIteratorLevel::Para => self.order.paragraphs.is_empty(),
            PageIteratorLevel::TextLine => self.order.paragraphs.iter().all(|rows| rows.is_empty()),
        }
    }

    /// `PageIterator::Next`: advance one element at the level it was built for,
    /// and answer whether that stayed inside the level. The name differs from
    /// the C++ so it cannot be mistaken for `Iterator::next`.
    pub fn advance(&mut self) -> bool {
        if !self.started {
            self.started = true;
            return !self.empty(PageIteratorLevel::Para);
        }
        match self.level {
            PageIteratorLevel::Block | PageIteratorLevel::Para => {
                if self.para + 1 >= self.order.paragraphs.len() {
                    false
                } else {
                    self.para += 1;
                    self.line = 0;
                    true
                }
            }
            PageIteratorLevel::TextLine => {
                if self.line + 1 < self.order.rows_of(self.para).len() {
                    self.line += 1;
                    return true;
                }
                // Move on to the next paragraph that has a line.
                let mut probe = self.para + 1;
                while probe < self.order.paragraphs.len() && self.order.rows_of(probe).is_empty() {
                    probe += 1;
                }
                if probe >= self.order.paragraphs.len() {
                    false
                } else {
                    self.para = probe;
                    self.line = 0;
                    true
                }
            }
        }
    }

    /// `PageIterator::IsAtBeginningOf`: the reader is at the first element of
    /// the given level while walking the finer one.
    pub fn is_at_beginning_of(
        &self,
        level: PageIteratorLevel,
        finer_level: PageIteratorLevel,
    ) -> bool {
        match (level, finer_level) {
            (PageIteratorLevel::Block, _) => self.para == 0 && self.line == 0,
            (PageIteratorLevel::Para, PageIteratorLevel::TextLine) => self.line == 0,
            (PageIteratorLevel::Para, _) => true,
            (PageIteratorLevel::TextLine, _) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_info(left: i32, right: i32) -> RowInfo {
        RowInfo {
            pix_ldistance: left,
            pix_rdistance: right,
            ..Default::default()
        }
    }

    /// `ParagraphReadingOrder::from_row_owners` groups rows by paragraph and
    /// drops rows the detection left unowned, in row order.
    /// An empty page is a legal input to the detection and yields no owners.
    #[test]
    fn an_empty_page_detects_nothing() {
        let mut owners: Vec<Option<usize>> = Vec::new();
        let mut paras: Vec<crate::ccstruct::ocrpara::Para> = Vec::new();
        let mut theory = ParagraphTheory::new();
        detect_paragraphs(&[], &mut owners, &mut paras, &mut theory);
        assert!(owners.is_empty());
        assert!(paras.is_empty());
    }

    #[test]
    fn reading_order_groups_the_row_owners() {
        let order =
            ParagraphReadingOrder::from_row_owners(&[Some(0), Some(0), Some(1), None, Some(2)]);
        assert_eq!(order.paragraphs, vec![vec![0, 1], vec![2], vec![4]]);
        assert_eq!(order.rows_of(1), &[2]);
    }

    /// A `PageIterator` walks paragraphs and text lines in reading order and
    /// stops after the last one.
    #[test]
    fn paragraph_iterator_walks_paragraphs_and_lines() {
        let order = ParagraphReadingOrder::from_row_owners(&[Some(0), Some(0), Some(1), Some(2)]);

        let mut it = ParagraphIterator::new(&order, PageIteratorLevel::Para);
        assert_eq!(it.para_index(), 0);
        assert!(it.advance(), "first paragraph");
        assert!(it.advance(), "second paragraph");
        assert_eq!(it.para_index(), 1);
        assert!(it.advance(), "third paragraph");
        assert!(!it.advance(), "past the last paragraph");

        let mut it = ParagraphIterator::new(&order, PageIteratorLevel::TextLine);
        assert!(it.advance(), "first line");
        assert_eq!((it.para_index(), it.line_index()), (0, 0));
        assert!(it.advance(), "second line of the first paragraph");
        assert_eq!((it.para_index(), it.line_index()), (0, 1));
        assert!(it.advance(), "first line of the second paragraph");
        assert_eq!((it.para_index(), it.line_index()), (1, 2));
        assert!(it.advance(), "the single line of the third paragraph");
        assert_eq!((it.para_index(), it.line_index()), (2, 3));
        assert!(!it.advance(), "past the last line");
    }

    /// The empty page and the beginning-of-level queries.
    #[test]
    fn paragraph_iterator_handles_empty_pages() {
        let empty = ParagraphReadingOrder::default();
        let mut it = ParagraphIterator::new(&empty, PageIteratorLevel::TextLine);
        assert!(it.empty(PageIteratorLevel::Block));
        assert!(it.empty(PageIteratorLevel::TextLine));
        assert_eq!(it.line_index(), 0, "no row is safe to query");
        assert!(!it.advance(), "an empty page has nowhere to go");

        let order = ParagraphReadingOrder::from_row_owners(&[Some(0), Some(0), Some(1)]);
        let mut it = ParagraphIterator::new(&order, PageIteratorLevel::TextLine);
        assert!(it.advance());
        assert!(it.is_at_beginning_of(PageIteratorLevel::Block, PageIteratorLevel::TextLine));
        assert!(it.is_at_beginning_of(PageIteratorLevel::Para, PageIteratorLevel::TextLine));
        assert!(it.advance());
        assert!(!it.is_at_beginning_of(PageIteratorLevel::Para, PageIteratorLevel::TextLine));
        assert!(it.advance());
        assert!(it.is_at_beginning_of(PageIteratorLevel::Para, PageIteratorLevel::TextLine));
    }

    #[test]
    fn list_marks_are_single_characters() {
        assert!(ascii_likely_list_item("*"));
        assert!(ascii_likely_list_item("o"));
        assert!(!ascii_likely_list_item("**"));
        // "+" is one of the C++'s marks ("0Oo*.,+."), so take "?":
        assert!(ascii_likely_list_item("+"));
        assert!(!ascii_likely_list_item("?"));
    }

    #[test]
    fn numerals_and_letters_start_list_items() {
        for word in ["1.", "(2)", "iii.", "[C-4]", "3.5.", "A"] {
            assert!(ascii_likely_list_item(word), "{word} is a list item");
        }
        // A single latin letter is a marker on its own (think "A." or "B)"),
        // and the empty string falls straight through the scan, so the C++
        // reports it as a list item too.
        assert!(ascii_likely_list_item("x"));
        assert!(ascii_likely_list_item(""));
        for word in ["hello", "1.2.3.4"] {
            assert!(!ascii_likely_list_item(word), "{word} is not a list item");
        }
    }

    #[test]
    fn the_hypotheses_decide_the_line_type() {
        let mut row = RowScratchRegisters::init(&row_info(10, 20));
        assert_eq!(row.get_line_type(), LineType::Unknown);
        row.set_start_line();
        assert_eq!(row.get_line_type(), LineType::Start);
        row.set_body_line();
        assert_eq!(row.get_line_type(), LineType::Multiple);
        row.hypotheses.clear();
        row.set_body_line();
        assert_eq!(row.get_line_type(), LineType::Body);
    }

    #[test]
    fn adding_a_model_replaces_the_model_less_hypothesis() {
        let mut row = RowScratchRegisters::init(&row_info(10, 20));
        row.set_start_line();
        assert_eq!(row.hypotheses.len(), 1);
        row.add_start_line(ModelRef::Model(3));
        assert_eq!(row.hypotheses.len(), 1, "the bare hypothesis is gone");
        assert_eq!(row.hypotheses[0].model, Some(ModelRef::Model(3)));
        assert_eq!(
            row.get_line_type_of(Some(ModelRef::Model(3))),
            LineType::Start
        );
        // A crown is not a strong model.
        row.hypotheses.clear();
        row.add_start_line(ModelRef::CrownLeft);
        let mut strong = Vec::new();
        row.start_hypotheses(&mut strong);
        assert!(strong.is_empty());
        assert!(strong_model(Some(ModelRef::Model(3))));
    }

    #[test]
    fn unique_hypotheses_report_their_model() {
        let mut row = RowScratchRegisters::init(&row_info(10, 20));
        row.add_body_line(ModelRef::Model(1));
        assert_eq!(row.unique_body_hypothesis(), Some(ModelRef::Model(1)));
        assert_eq!(row.unique_start_hypothesis(), None);
        row.add_start_line(ModelRef::Model(2));
        assert_eq!(row.unique_body_hypothesis(), None, "two hypotheses");
    }

    #[test]
    fn the_indent_model_picks_the_aligned_side() {
        let row = RowScratchRegisters::init(&row_info(7, 13));
        assert_eq!(row.alignside_indent(ParagraphJustification::Left), 7);
        assert_eq!(row.alignside_indent(ParagraphJustification::Right), 13);
        assert_eq!(row.offside_indent(ParagraphJustification::Left), 13);
        // An unknown justification takes the larger indent.
        assert_eq!(row.alignside_indent(ParagraphJustification::Unknown), 13);
    }

    #[test]
    fn discarding_keeps_only_the_listed_models() {
        let mut row = RowScratchRegisters::init(&row_info(10, 20));
        row.add_start_line(ModelRef::Model(1));
        row.add_body_line(ModelRef::Model(2));
        row.discard_non_matching_hypotheses(&[ModelRef::Model(2)]);
        assert_eq!(row.hypotheses.len(), 1);
        assert_eq!(row.hypotheses[0].model, Some(ModelRef::Model(2)));
    }
}

/// Branches of the paragraph pass's pure helpers that had no test: the model
/// strength, the list-item tests, the two word-attribute tests and `Epsilon`.
#[cfg(test)]
mod branch_tests {
    use super::*;

    /// `strong_model` is every model but the two crowns, and none at all.
    #[test]
    fn only_the_crowns_are_weak_models() {
        assert!(!strong_model(None));
        assert!(!strong_model(Some(ModelRef::CrownLeft)));
        assert!(!strong_model(Some(ModelRef::CrownRight)));
        for index in [0usize, 1, 7] {
            assert!(strong_model(Some(ModelRef::Model(index))), "model {index}");
        }
    }

    /// The ASCII list test is the marker or the numeral, and the C++'s numeral
    /// test answers true for a single Latin letter and for nothing at all — a
    /// quirk the port keeps.
    #[test]
    fn ascii_list_items_keep_the_numeral_quirks() {
        assert!(ascii_likely_list_item("*"), "a bullet is a list mark");
        assert!(
            ascii_likely_list_item("1."),
            "and a numeral is a list number"
        );
        assert!(
            ascii_likely_list_item("a"),
            "the C++ calls a single letter a numeral"
        );
        assert!(
            ascii_likely_list_item(""),
            "and calls the empty string one too"
        );
        assert!(
            !ascii_likely_list_item("word"),
            "an ordinary word is neither"
        );
    }

    /// A single unicode list mark is a list item; an ordinary word is not.
    #[test]
    fn unicode_list_items_cover_marks_and_words() {
        assert!(uni_likely_list_item("•"), "a bullet");
        assert!(!uni_likely_list_item("word"), "an ordinary word");
        assert!(ascii_likely_list_item("•") || uni_likely_list_item("•"));
    }

    /// The leftmost word's attributes: an empty word ends an idea, a capital or
    /// opening punctuation starts one, a list item does both, and terminal
    /// punctuation ends it.
    #[test]
    fn the_left_word_attributes_follow_their_rules() {
        assert_eq!(left_word_attributes(""), (false, false, true), "empty");
        assert_eq!(
            left_word_attributes("Hello"),
            (false, true, false),
            "capital"
        );
        assert_eq!(
            left_word_attributes("hello"),
            (false, false, false),
            "lowercase"
        );
        assert_eq!(
            left_word_attributes("("),
            (false, true, false),
            "opening mark"
        );
        assert_eq!(
            left_word_attributes(")"),
            (false, false, true),
            "terminal mark"
        );
        assert_eq!(
            left_word_attributes("*"),
            (true, true, false),
            "a list item"
        );
        // The ASCII branch must not treat an uppercase letter after an opening
        // quote as a Roman-numeral list marker. The unicharset-aware check
        // does, which is why `uni_likely_list_item` stays separate.
        assert_eq!(
            left_word_attributes("\"A"),
            (false, true, true),
            "a quoted capital is not a list item; the quote is terminal punctuation"
        );
        assert!(
            uni_likely_list_item("\"A"),
            "the unicharset path sees the roman numeral"
        );
    }

    /// The rightmost word's attributes: an empty word ends an idea, terminal or
    /// opening punctuation ends one, and a plain word does neither.
    #[test]
    fn the_right_word_attributes_follow_their_rules() {
        assert_eq!(right_word_attributes(""), (false, false, true), "empty");
        assert_eq!(
            right_word_attributes("world"),
            (false, false, false),
            "a word"
        );
        assert_eq!(
            right_word_attributes("end."),
            (false, false, true),
            "a full stop"
        );
        assert_eq!(
            right_word_attributes("("),
            (false, false, true),
            "an opening mark"
        );
        assert_eq!(
            right_word_attributes("*"),
            (true, true, false),
            "a list item"
        );
    }

    /// `Epsilon` is four fifths of the space, with integer division's truncation.
    #[test]
    fn epsilon_is_four_fifths_of_the_space() {
        assert_eq!(epsilon(10), 8);
        assert_eq!(epsilon(5), 4);
        assert_eq!(epsilon(1), 0, "truncated");
        assert_eq!(epsilon(0), 0);
    }
}

/// Port of the harness in upstream `unittest/paragraphs_test.cc`. It imagines
/// each fixture line is typewriter ASCII with 10-pixel characters and 30-pixel
/// line spacing, builds the `RowInfo`s the detection consumes, runs the real
/// detection, and compares the paragraph breaks it found against the fixture's
/// hand-annotated ground truth.
///
/// The upstream cases are kept as data (`TextAndModel`), one Rust function per
/// fixture, so the expectations stay checkable against the C++ file.
#[cfg(test)]
mod upstream_tests {
    use super::*;
    use crate::ccstruct::ocrpara::{Para, ParagraphModel};

    /// `AsciiToRowInfo` (paragraphs_test.cc:43) constants.
    const K_CHAR_WIDTH: i32 = 10;
    const K_LINE_SPACE: i32 = 30;

    /// `split(s, ' ')` (helpers.h:51) — non-empty tokens only, so a
    /// whitespace-only line yields zero words.
    fn split_nonempty(s: &str, c: char) -> Vec<String> {
        s.split(c)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// `AsciiToRowInfo` (paragraphs_test.cc:43), including the early return for
    /// a line with no words.
    fn ascii_to_row_info(text: &str, row_number: i32) -> RowInfo {
        let mut info = RowInfo {
            text: text.to_string(),
            ltr: true,
            has_leaders: text.contains("...") || text.contains(". . ."),
            has_drop_cap: false,
            pix_ldistance: 0,
            pix_rdistance: 0,
            pix_xheight: K_CHAR_WIDTH as f32,
            average_interword_space: K_CHAR_WIDTH,
            ..Default::default()
        };
        let words = split_nonempty(text, ' ');
        info.num_words = words.len() as i32;
        if words.is_empty() {
            return info;
        }
        info.lword_text = words[0].clone();
        info.rword_text = words[words.len() - 1].clone();
        let lspace = text.len() - text.trim_start_matches(' ').len();
        let rspace = text.len() - text.trim_end_matches(' ').len();

        let top = -K_LINE_SPACE * row_number;
        let bottom = top - K_LINE_SPACE;
        let row_right = K_CHAR_WIDTH * text.len() as i32;
        let lword_width = K_CHAR_WIDTH * info.lword_text.len() as i32;
        let rword_width = K_CHAR_WIDTH * info.rword_text.len() as i32;
        info.pix_ldistance = lspace as i32 * K_CHAR_WIDTH;
        info.pix_rdistance = rspace as i32 * K_CHAR_WIDTH;
        info.lword_box = GridBox {
            left: info.pix_ldistance,
            bottom,
            right: info.pix_ldistance + lword_width,
            top,
        };
        info.rword_box = GridBox {
            left: row_right - info.pix_rdistance - rword_width,
            bottom,
            right: row_right - info.pix_rdistance,
            top,
        };
        let (li, sb, eb) = left_word_attributes(&info.lword_text);
        info.lword_indicates_list_item = li;
        info.lword_likely_starts_idea = sb;
        info.lword_likely_ends_idea = eb;
        let (li, sb, eb) = right_word_attributes(&info.rword_text);
        info.rword_indicates_list_item = li;
        info.rword_likely_starts_idea = sb;
        info.rword_likely_ends_idea = eb;
        info
    }

    /// `TextModelInputType` (paragraphs_test.cc:31). The variants keep the
    /// upstream names, `P` prefix included.
    #[allow(clippy::enum_variant_names)]
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    enum TextModelInputType {
        PCont,
        PStart,
        PNone,
    }

    /// `TextAndModel` (paragraphs_test.cc:37): the fixture line and its truth.
    struct TextAndModel {
        ascii: &'static str,
        model_type: TextModelInputType,
        model: ParagraphModel,
        is_very_first_or_continuation: bool,
        is_list_item: bool,
    }

    fn unknown() -> ParagraphModel {
        ParagraphModel::default()
    }
    fn left(first_indent: i32, body_indent: i32) -> ParagraphModel {
        ParagraphModel::new(
            ParagraphJustification::Left,
            0,
            first_indent,
            body_indent,
            0,
        )
    }
    fn right() -> ParagraphModel {
        ParagraphModel::new(ParagraphJustification::Right, 0, 0, 0, 0)
    }

    /// Build one fixture entry; `PModel()` is [`unknown`].
    fn tm(
        ascii: &'static str,
        model_type: TextModelInputType,
        model: ParagraphModel,
        is_very_first_or_continuation: bool,
        is_list_item: bool,
    ) -> TextAndModel {
        TextAndModel {
            ascii,
            model_type,
            model,
            is_very_first_or_continuation,
            is_list_item,
        }
    }

    /// `EvaluateParagraphDetection` (paragraphs_test.cc:106): no incorrect or
    /// missed break, no poorly matched model, and the crown/list flags agree.
    fn evaluate(correct: &[TextAndModel], row_owners: &[Option<usize>], paras: &[Para]) {
        assert_eq!(row_owners.len(), correct.len());
        let (mut incorrect_breaks, mut missed_breaks) = (0, 0);
        let (mut poorly_matched_models, mut bad_crowns, mut bad_list_items) = (0, 0, 0);
        for i in 1..correct.len() {
            let has_break = correct[i].model_type != TextModelInputType::PCont;
            let detected_break = row_owners[i - 1] != row_owners[i];
            if has_break && !detected_break {
                missed_breaks += 1;
            }
            if detected_break && !has_break {
                incorrect_breaks += 1;
            }
            if has_break {
                let owner = row_owners[i].expect("every row owns a paragraph");
                let para = &paras[owner];
                if correct[i].model_type == TextModelInputType::PNone {
                    if para.model.is_some() {
                        poorly_matched_models += 1;
                    }
                } else if correct[i].model.justification != ParagraphJustification::Unknown {
                    let matches = para
                        .model
                        .as_ref()
                        .is_some_and(|m| correct[i].model.comparable(m));
                    if !matches {
                        poorly_matched_models += 1;
                    }
                }
                if correct[i].is_very_first_or_continuation != para.is_very_first_or_continuation {
                    bad_crowns += 1;
                }
                if correct[i].is_list_item != para.is_list_item {
                    bad_list_items += 1;
                }
            }
        }
        assert_eq!(
            incorrect_breaks, 0,
            "incorrect paragraph breaks: {row_owners:?}"
        );
        assert_eq!(missed_breaks, 0, "missed paragraph breaks: {row_owners:?}");
        assert_eq!(
            poorly_matched_models, 0,
            "poorly matched models: {row_owners:?}"
        );
        assert_eq!(bad_list_items, 0, "bad list items: {row_owners:?}");
        assert_eq!(bad_crowns, 0, "bad crowns: {row_owners:?}");
    }

    /// `TestParagraphDetection` (paragraphs_test.cc:183): build the rows, run
    /// the detection, evaluate. `rows` may be a prefix of a fixture, which is
    /// how `TestSubtleCrown` skips its trailing PNONE line.
    fn test_paragraph_detection(rows: &[TextAndModel], initial_models: &[ParagraphModel]) {
        let row_infos: Vec<RowInfo> = rows
            .iter()
            .enumerate()
            .map(|(i, t)| ascii_to_row_info(t.ascii, i as i32))
            .collect();
        let mut row_owners = Vec::new();
        let mut paras: Vec<Para> = Vec::new();
        let mut theory = ParagraphTheory::new();
        for m in initial_models {
            theory.add_model(m);
        }
        detect_paragraphs(&row_infos, &mut row_owners, &mut paras, &mut theory);
        evaluate(rows, &row_owners, &paras);
    }

    /// `TEST(ParagraphsTest, ListItemsIdentified)`.
    #[test]
    fn upstream_list_items_identified() {
        for word in [
            "iii", "A.", "B.", "C.", "1.", "2.", "3.", "1", "2", "3", "[[1]]", "A-1.", "A-2",
            "(A)(i)",
        ] {
            assert!(ascii_likely_list_item(word), "{word} is a list item");
        }
        for word in ["The", "first", "house", "Oregonian.", "on."] {
            assert!(!ascii_likely_list_item(word), "{word} is not a list item");
        }
    }

    /// `kTwoSimpleParagraphs` (paragraphs_test.cc:229).
    fn k_two_simple_paragraphs() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "  Look here, I have a paragraph.",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "This paragraph starts at the top",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "of the page and takes 3 lines.  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Here I have a second paragraph",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "which indicates that the first  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph is not a continuation ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "from a previous page, as it is  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "indented just like this second  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph.                      ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_simple_paragraph_detection() {
        test_paragraph_detection(&k_two_simple_paragraphs(), &[]);
    }

    /// `kFewCluesWithCrown` (paragraphs_test.cc:258).
    fn k_few_clues_with_crown() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "This paragraph starts at the top",
                PStart,
                left(20, 0),
                true,
                false,
            ),
            tm(
                "of the page and takes two lines.",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Here I have a second paragraph",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "which indicates that the first  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph is a continuation from",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "a previous page, as it is       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "indented just like this second  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph.                      ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_few_clues_with_crown() {
        test_paragraph_detection(&k_few_clues_with_crown(), &[]);
    }

    /// `kCrownedParagraph` (paragraphs_test.cc:275).
    fn k_crowned_paragraph() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "The first paragraph on a page is",
                PStart,
                left(20, 0),
                true,
                false,
            ),
            tm(
                "often not indented as the rest  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "of the paragraphs are.  Nonethe-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "less it should be counted as the",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "same type of paragraph.         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  The second and third para-    ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "graphs are both indented two    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "spaces.                         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  The first paragraph has what  ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "fmt refers to as a 'crown.'     ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_crown_paragraph_detection() {
        test_paragraph_detection(&k_crowned_paragraph(), &[]);
    }

    /// `kFlushLeftParagraphs` (paragraphs_test.cc:294) — an indent-free model.
    fn k_flush_left_paragraphs() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "It  is sometimes  the case  that",
                PStart,
                left(0, 0),
                false,
                false,
            ),
            tm(
                "flush  left   paragraphs  (those",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "with  no  body  indent)  are not",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "actually crowns.                ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Instead,  further paragraphs are",
                PStart,
                left(0, 0),
                false,
                false,
            ),
            tm(
                "also flush left aligned.  Usual-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "ly,  these  paragraphs  are  set",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "apart vertically  by some white-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "space,  but you can also  detect",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "them by observing  the big empty",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "space at the  ends  of the para-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "graphs.                         ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_real_flush_left_paragraphs() {
        test_paragraph_detection(&k_flush_left_paragraphs(), &[]);
    }

    /// `kRightAligned` (paragraphs_test.cc:342).
    fn k_right_aligned() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "Right-aligned paragraphs are",
                PStart,
                right(),
                false,
                false,
            ),
            tm(
                "   uncommon in Left-to-Right",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "      languages, but they do",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "                      exist.",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "    Mostly, however, they're",
                PStart,
                right(),
                false,
                false,
            ),
            tm(
                " horribly tiny paragraphs in",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  tables on which we have no",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "             chance anyways.",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_right_aligned_paragraph() {
        test_paragraph_detection(&k_right_aligned(), &[]);
    }

    /// `kSubtleCrown` (paragraphs_test.cc:466): upstream runs only the first
    /// `countof - 1` rows, which drops the trailing PNONE page number.
    fn k_subtle_crown() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "The first paragraph on a page is",
                PStart,
                left(20, 0),
                true,
                false,
            ),
            tm(
                "often not indented as the rest  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "of the paragraphs are.  Nonethe-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "less it should be counted as the",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "same type of paragraph.         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Even a short second paragraph ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "should suffice.                 ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "             1235               ",
                PNone,
                unknown(),
                false,
                false,
            ),
        ]
    }

    #[test]
    fn upstream_subtle_crown() {
        let rows = k_subtle_crown();
        let n = rows.len() - 1; // the upstream `countof - 1`
        test_paragraph_detection(&rows[..n], &[]);
    }

    fn center() -> ParagraphModel {
        ParagraphModel::new(ParagraphJustification::Center, 0, 0, 0, 0)
    }
    fn left_margin(margin: i32) -> ParagraphModel {
        ParagraphModel::new(ParagraphJustification::Left, margin, 0, 0, 0)
    }
    fn left_body(body_indent: i32) -> ParagraphModel {
        ParagraphModel::new(ParagraphJustification::Left, 0, 0, body_indent, 0)
    }

    /// `kSingleFullPageContinuation` (paragraphs_test.cc:298).
    fn k_single_full_page_continuation() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "sometimes a page is one giant",
                PStart,
                left(20, 0),
                true,
                false,
            ),
            tm(
                "continuation.  It flows  from",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "line to  line, using the full",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "column  width  with  no clear",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph  break,  because it",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "actually doesn't have one. It",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "is the  middle of one monster",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph continued  from the",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "previous page and  continuing",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "onto the  next  page.  There-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "fore,  it  ends  up   getting",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "marked  as a  crown  and then",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "getting re-marked as any  ex-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "isting model.  Not great, but",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestSingleFullPageContinuation)`: an existing
    /// left model with a 10-pixel tolerance must absorb every line.
    #[test]
    fn upstream_single_full_page_continuation() {
        let rows = k_single_full_page_continuation();
        let initial = [ParagraphModel::new(
            ParagraphJustification::Left,
            0,
            20,
            0,
            10,
        )];
        test_paragraph_detection(&rows, &initial);
    }

    /// `kTinyParagraphs` (paragraphs_test.cc:344).
    fn k_tiny_paragraphs() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "  Occasionally, interspersed with",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "obvious paragraph text, you might",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "find short exchanges of dialogue ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "between characters.              ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  'Oh?'                          ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "  'Don't be confused!'           ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "  'Not me!'                      ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "  One naive approach would be to ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "mark a new paragraph whenever one",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "of the statistics (left, right or",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "center)  changes  from  one text-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "line  to  the  next.    Such   an",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "approach  would  misclassify  the",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "tiny paragraphs above as a single",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph.                       ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestTinyParagraphs)`.
    #[test]
    fn upstream_tiny_paragraphs() {
        test_paragraph_detection(&k_tiny_paragraphs(), &[]);
    }

    /// `kComplexPage1` (paragraphs_test.cc:366): centered title, body paragraphs,
    /// a block quote and a numbered list on one page.
    fn k_complex_page_1() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "       Awesome                  ",
                PStart,
                center(),
                false,
                false,
            ),
            tm(
                "   Centered Title               ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                " Paragraph Detection            ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "      OCR TEAM                  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  10 November 2010              ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "                                ",
                PNone,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Look here, I have a paragraph.",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "This paragraph starts at the top",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "of the page and takes 3 lines.  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Here I have a second paragraph",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "which indicates that the first  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph is not a continuation ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "from a previous page, as it is  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "indented just like this second  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph.                      ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   Here is a block quote. It    ",
                PStart,
                left_margin(30),
                true,
                false,
            ),
            tm(
                "   looks like the prior text    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   but it  is indented  more    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   and is fully justified.      ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  So how does one deal with     ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "centered text, block quotes,    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "normal paragraphs, and lists    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "like what follows?              ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "1. Make a plan.                 ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "2. Use a heuristic, for example,",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   looking for lines where the  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   first word of the next line  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   would fit on the previous    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   line.                        ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "8. Try to implement the plan in ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   Python and try it out.       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "4. Determine how to fix the     ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   mistakes.                    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "5. Repeat.                      ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "  For extra painful penalty work",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "you can try to identify source  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "code.  Ouch!                    ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestComplexPage1)`.
    #[test]
    fn upstream_complex_page_1() {
        test_paragraph_detection(&k_complex_page_1(), &[]);
    }

    /// `kComplexPage2` (paragraphs_test.cc:409): the same page, wider. The first
    /// list line is a continuation in the upstream truth, which the fixture keeps
    /// exactly (the C++ marks it `// BUG!!`).
    fn k_complex_page_2() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "       Awesome                     ",
                PStart,
                center(),
                false,
                false,
            ),
            tm(
                "   Centered Title                  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                " Paragraph Detection               ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "      OCR TEAM                     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  10 November 2010                 ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "                                   ",
                PNone,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Look here, I have a paragraph.   ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "This paragraph starts at the top of",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "the page and takes 3 lines.        ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Here I have a second paragraph   ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "which indicates that the first     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "paragraph is not a continuation    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "from a previous page, as it is in- ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "dented just like this second para- ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "graph.                             ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   Here is a block quote. It       ",
                PStart,
                left_margin(30),
                true,
                false,
            ),
            tm(
                "   looks like the prior text       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   but it  is indented  more       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   and is fully justified.         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  So how does one deal with center-",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "ed text, block quotes, normal para-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "graphs, and lists like what follow?",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "1. Make a plan.                    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "2. Use a heuristic, for example,   ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   looking for lines where the     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   first word of the next line     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "   would fit on the previous line. ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "8. Try to implement the plan in    ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   Python and try it out.          ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "4. Determine how to fix the        ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "   mistakes.                       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "5. Repeat.                         ",
                PStart,
                left_body(30),
                false,
                true,
            ),
            tm(
                "  For extra painful penalty work   ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "you can try to identify source     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "code.  Ouch!                       ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestComplexPage2)`.
    #[test]
    fn upstream_complex_page_2() {
        test_paragraph_detection(&k_complex_page_2(), &[]);
    }

    /// `TEST(ParagraphsTest, TestStrayLineInBlock)` (paragraphs_test.cc:474):
    /// the full `kSubtleCrown`, including the trailing page number, unlike
    /// [`upstream_subtle_crown`].
    #[test]
    fn upstream_stray_line_in_block() {
        test_paragraph_detection(&k_subtle_crown(), &[]);
    }

    /// `kUnlvRep3AO` (paragraphs_test.cc:478): a UNLV-style annual-report page.
    fn k_unlv_rep3ao() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "    Defined contribution plans cover employees in Australia, New",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "Zealand, Spain, the United Kingdom and some U.S. subsidiaries.  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "In addition, employees in the U.S. are eligible to participate in    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "deﬁned contribution plans (Employee Savings Plans) by contribut-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "ing a portion of their compensation. The Company matches com- ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "pensation, depending on Company proﬁt levels. Contributions    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "charged to income for deﬁned contribution plans were $92 in    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "1993, $98 in 1992 and $89 in 1991.                             ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     In addition to providing pension beneﬁts, the Company pro- ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "vides certain health care and life insurance beneﬁts to retired     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "employees. As discussed in Note A, the Company adopted FASB   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Statement No. 106 effective January 1, 1992. Previously, the     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Company recognized the cost of providing these beneﬁts as the     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "beneﬁts were paid. These pretax costs amounted to $53 in 1991.   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "The Company continues to fund most of the cost of these medical ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "and life insurance beneﬁts in the year incurred.                ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     The U.S. plan covering the parent company is the largest plan.",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "It provides medical and life insurance beneﬁts including hospital,  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "physicians’ services and major medical expense beneﬁts and life   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "insurance beneﬁts. The plan provides beneﬁts supplemental to    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Medicare after retirees are eligible for these beneﬁts. The cost of  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "these beneﬁts are shared by the Company and the retiree, with the  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Company portion increasing as the retiree has increased years of   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "credited service. The Company has the ability to change these    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "beneﬁts at any time.                                            ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     Effective October 1993, the Company amended its health   ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "beneﬁts plan in the U.S. to cap the cost absorbed by the Company ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "at approximately twice the 1993 cost per person for employees who",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "retire after December 31, 1993. The effect of this amendment was ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "to reduce the December 31, 1993 accumulated postretirement   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "beneﬁt obligation by $327. It also reduced the net periodic postre- ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "tirement cost by $21 for 1993 and is estimated to reduce this cost  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "for 1994 by approximately $83.                                     ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestUnlvInsurance)`.
    #[test]
    fn upstream_unlv_insurance() {
        test_paragraph_detection(&k_unlv_rep3ao(), &[]);
    }

    /// `kTableOfContents` (paragraphs_test.cc:545): leader-dot entries, each a list
    /// item.
    fn k_table_of_contents() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "1 Hmong People ........... 1",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "   Hmong Origins . . . . . 1",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "    Language . . . . . . . 1",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "     Proverbs . . . . . .  2",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "        Discussion . . . . 2",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "     Riddles . . . . . . . 2",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "        Discussion . . . . 3",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "     Appearance . . . . .  3",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "   Hmong History . . . . . 4",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "    Hmong in SE Asia . . . 4",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "    Hmong in the West . . .5",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "    Hmong in the USA . . . 5",
                PStart,
                unknown(),
                false,
                false,
            ),
            tm(
                "        Discussion . . . . 6",
                PStart,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, TestSplitsOutLeaderLines)`.
    #[test]
    fn upstream_splits_out_leader_lines() {
        test_paragraph_detection(&k_table_of_contents(), &[]);
    }

    /// `kTextWithSourceCode` (paragraphs_test.cc:568): source code must not create
    /// stray paragraph breaks.
    fn k_text_with_source_code() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "  A typical page of a programming book may contain",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "examples of source code to exemplify an algorithm ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "being described in prose.  Such examples should be",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "rendered as lineated text, meaning text with      ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "explicit line breaks but without extra inter-line ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "spacing.  Accidentally finding stray paragraphs in",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "source code would lead to a bad reading experience",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "when the text is re-flowed.                       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  Let's show this by describing the function fact-",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "orial.  Factorial is a simple recursive function  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "which grows very quickly.  So quickly, in fact,   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "that the typical C implementation will only work  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "for values less than about 12:                    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "                                                  ",
                PNone,
                unknown(),
                false,
                false,
            ),
            tm(
                "  # Naive implementation in C                     ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  int factorial(int n) {                          ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "    if (n < 2)                                    ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "      return 1;                                   ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "    return  n * factorial(n - 1);                 ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  }                                               ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "                                                  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "  The C programming language does not have built- ",
                PStart,
                left(20, 0),
                false,
                false,
            ),
            tm(
                "in support for detecting integer overflow, so this",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "naive implementation simply returns random values ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "if even a moderate sized n is provided.           ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, NotDistractedBySourceCode)`.
    #[test]
    fn upstream_not_distracted_by_source_code() {
        test_paragraph_detection(&k_text_with_source_code(), &[]);
    }

    /// `kOldManAndSea` (paragraphs_test.cc:607): prose with many short quoted
    /// paragraphs that must not be over-split.
    fn k_old_man_and_sea() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "royal  palm  which  are called  guano  and  in it  there was a bed,  a",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "table, one chair, and a place on the dirt floor to cook with charcoal.",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "On  the  brown  walls  of  the ﬂattened,  overlapping  leaves  of  the",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "sturdy  fibered guano  there  was  a  picture in  color of  the Sacred",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Heart  of  Jesus  and  another  of  the  Virgin  of Cobre.  These were",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "relics of  his wife.   Once there had been  a tinted photograph of his",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "wife on  the wall  but he  had taken  it  down because it made him too",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "lonely to see it and it was on the shelf in the corner under his clean",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "shirt.                                                                ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"What  do  you  have  to  eat?\"     the  boy   asked.          ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"A pot of yellow rice with fish. Do you want some?\"            ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"No. I will eat at home. Do you want me to make the fire?\"   ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"No. I will make it later on. Or I may eat the rice cold.\"     ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"May I take the cast net?\"                                     ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"Of course.\"                                                   ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     There was  no  cast net  and  the boy  remembered  when  they had",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "sold it.   But they went through  this fiction every day. There was no",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "pot of yellow rice and fish and the boy knew this too.                  ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"Eighty-five  is a lucky number,\"  the  old  man  said.   \"How",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "would  you  like to see  me  bring one  in that dressed out over a thou-",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "sand pounds?                                                            ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"I'll get the cast net and go for sardines.  Will you sit in the sun",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "in the doorway?\"                                                         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"Yes.  I have yesterday's paper and I will read the baseball.\"   ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     The boy  did not  know  whether  yesterday's paper  was a fiction",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "too.  But the old man brought it out from under the bed.              ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"Pedrico gave it to me at the bodega,\" he explained.              ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"I'll be back when I have the sardines.  I'll keep yours and mine",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "together  on ice  and  we  can  share  them  in the  morning.   When I",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "come back you can tell me about the baseball.\"                       ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"The Yankees cannot lose.\"                                     ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"But I fear the Indians of Cleveland.\"                         ",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "     \"Have faith  in  the Yankees  my son.   Think of  the great  Di-",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "Maggio.\"                                                             ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "     \"I  fear both  the Tigers of Detroit  and the  Indians of Cleve-",
                PStart,
                left(50, 0),
                false,
                false,
            ),
            tm(
                "land.\"                                                               ",
                PCont,
                unknown(),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, NotOverlyAggressiveWithBlockQuotes)`.
    #[test]
    fn upstream_not_overly_aggressive_with_block_quotes() {
        test_paragraph_detection(&k_old_man_and_sea(), &[]);
    }

    /// `kNewZealandIndex` (paragraphs_test.cc:691): an index page; each entry is
    /// its own list paragraph.
    fn k_new_zealand_index() -> Vec<TextAndModel> {
        use TextModelInputType::*;
        vec![
            tm(
                "Oats, 51                      ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "O'Brien, Gregory, 175         ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Occupational composition, 110,",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "   138                        ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "OECD rankings, 155, 172       ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Okiato (original capital), 47 ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Oil shock: 1974, xxx, 143; 1979,",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "   145                        ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Old Age Pensions, xxii, 89-90 ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Old World evils, 77           ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Oliver, W. H., 39, 77, 89     ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Olssen, Erik, 45, 64, 84      ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Olympic Games, 1924, 111, 144 ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Once on Chunuk Bair, 149      ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Once Were Warriors, xxxiii, 170",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "On—shore whaling, xvi         ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Opotiki, xix                  ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Orakau battle of, xviii, 57   ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "O’Regan, Tipene, 170, 198-99  ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Organic agriculture, 177      ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Orwell, George, 151           ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago, xvii, 45, 49-50, 70    ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago block, xvii             ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago Daily Times, 67         ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago Girls’ High School, xix, 61,",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "   85                         ",
                PCont,
                unknown(),
                false,
                false,
            ),
            tm(
                "Otago gold rushes, 61-63      ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago Peninsula, xx           ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otago Provincial Council, 68  ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Otaki, 33                     ",
                PStart,
                left_body(30),
                false,
                false,
            ),
            tm(
                "Owls Do Cry, 139              ",
                PStart,
                left_body(30),
                false,
                false,
            ),
        ]
    }

    /// `TEST(ParagraphsTest, IndexPageTest)`.
    #[test]
    fn upstream_index_page() {
        test_paragraph_detection(&k_new_zealand_index(), &[]);
    }
}
