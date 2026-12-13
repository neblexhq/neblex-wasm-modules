//! Port of ccstruct/ocrpara.{h,cpp}: the paragraph model and the PARA the
//! detection produces.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccmain::paragraphs::ParagraphJustification;

/// `NearlyEqual` (ccutil/host.h:51): true when the two values are within the
/// tolerance of each other.
pub fn nearly_equal(x: i32, y: i32, tolerance: i32) -> bool {
    let diff = x - y;
    diff <= tolerance && -diff <= tolerance
}

/// `ParagraphModel` (ocrpara.h:118): the indentation and justification a run of
/// paragraphs shares.
///
/// The whitespace of a line is described by `lmargin + lindent` (the distance
/// from the leftmost ink to the block's left edge) and `rmargin + rindent` (the
/// same on the right); the model says what those should be for a first line and
/// for a body line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParagraphModel {
    pub justification: ParagraphJustification,
    pub margin: i32,
    pub first_indent: i32,
    pub body_indent: i32,
    pub tolerance: i32,
}

impl Default for ParagraphModel {
    /// `ParagraphModel::ParagraphModel()` (ocrpara.h:137).
    fn default() -> Self {
        ParagraphModel {
            justification: ParagraphJustification::Unknown,
            margin: 0,
            first_indent: 0,
            body_indent: 0,
            tolerance: 0,
        }
    }
}

impl ParagraphModel {
    /// `ParagraphModel::ParagraphModel(justification, margin, first_indent,
    /// body_indent, tolerance)` (ocrpara.h:120): the constructor moves the
    /// smaller of the two indents into the margin, so one of the indents is
    /// always zero.
    pub fn new(
        justification: ParagraphJustification,
        margin: i32,
        first_indent: i32,
        body_indent: i32,
        tolerance: i32,
    ) -> Self {
        let added_margin = first_indent.min(body_indent);
        ParagraphModel {
            justification,
            margin: margin + added_margin,
            first_indent: first_indent - added_margin,
            body_indent: body_indent - added_margin,
            tolerance,
        }
    }

    /// `ParagraphModel::ValidFirstLine` (ocrpara.cpp:45).
    pub fn valid_first_line(&self, lmargin: i32, lindent: i32, rindent: i32, rmargin: i32) -> bool {
        match self.justification {
            ParagraphJustification::Left => nearly_equal(
                lmargin + lindent,
                self.margin + self.first_indent,
                self.tolerance,
            ),
            ParagraphJustification::Right => nearly_equal(
                rmargin + rindent,
                self.margin + self.first_indent,
                self.tolerance,
            ),
            ParagraphJustification::Center => nearly_equal(lindent, rindent, self.tolerance * 2),
            ParagraphJustification::Unknown => false,
        }
    }

    /// `ParagraphModel::ValidBodyLine` (ocrpara.cpp:59).
    pub fn valid_body_line(&self, lmargin: i32, lindent: i32, rindent: i32, rmargin: i32) -> bool {
        match self.justification {
            ParagraphJustification::Left => nearly_equal(
                lmargin + lindent,
                self.margin + self.body_indent,
                self.tolerance,
            ),
            ParagraphJustification::Right => nearly_equal(
                rmargin + rindent,
                self.margin + self.body_indent,
                self.tolerance,
            ),
            ParagraphJustification::Center => nearly_equal(lindent, rindent, self.tolerance * 2),
            ParagraphJustification::Unknown => false,
        }
    }

    /// `ParagraphModel::is_flush` (ocrpara.h:181): a left or right aligned model
    /// whose first and body indents agree.
    pub fn is_flush(&self) -> bool {
        (self.justification == ParagraphJustification::Left
            || self.justification == ParagraphJustification::Right)
            && (self.first_indent - self.body_indent).abs() <= self.tolerance
    }

    /// `ParagraphModel::Comparable` (ocrpara.cpp:73): whether the model is
    /// likely to agree with the other on most of the paragraphs it marks.
    pub fn comparable(&self, other: &ParagraphModel) -> bool {
        if self.justification != other.justification {
            return false;
        }
        if self.justification == ParagraphJustification::Center
            || self.justification == ParagraphJustification::Unknown
        {
            return true;
        }
        let tolerance = (self.tolerance + other.tolerance) / 4;
        nearly_equal(
            self.margin + self.first_indent,
            other.margin + other.first_indent,
            tolerance,
        ) && nearly_equal(
            self.margin + self.body_indent,
            other.margin + other.body_indent,
            tolerance,
        )
    }
}

/// `ParagraphModel::ToString` (ocrpara.cpp:85). The text is unchanged; Rust
/// reaches it through `Display::to_string`.
impl std::fmt::Display for ParagraphModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let alignment = match self.justification {
            ParagraphJustification::Left => "LEFT",
            ParagraphJustification::Right => "RIGHT",
            ParagraphJustification::Center => "CENTER",
            ParagraphJustification::Unknown => "UNKNOWN",
        };
        write!(
            f,
            "margin: {}, first_indent: {}, body_indent: {}, alignment: {}",
            self.margin, self.first_indent, self.body_indent, alignment
        )
    }
}

/// `PARA` (ocrpara.h:36): one paragraph, as the detection produces it. It only
/// references its model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Para {
    /// The model the paragraph fits, if one was found.
    pub model: Option<ParagraphModel>,
    pub is_list_item: bool,
    /// The first paragraph on a page often lacks a first line indent but still
    /// belongs to the same model as the rest of the body text.
    pub is_very_first_or_continuation: bool,
    /// Does the paragraph begin with a drop cap?
    pub has_drop_cap: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use ParagraphJustification::*;

    #[test]
    fn the_constructor_folds_the_smaller_indent_into_the_margin() {
        let m = ParagraphModel::new(Left, 0, 20, 0, 0);
        assert_eq!(m.margin, 0, "the body indent was already zero");
        assert_eq!(m.first_indent, 20);
        assert_eq!(m.body_indent, 0);
        // A block quote: both indents positive, so the smaller moves.
        let q = ParagraphModel::new(Left, 0, 30, 10, 0);
        assert_eq!(q.margin, 10);
        assert_eq!(q.first_indent, 20);
        assert_eq!(q.body_indent, 0);
    }

    #[test]
    fn a_left_model_accepts_the_indented_first_line() {
        let m = ParagraphModel::new(Left, 0, 20, 0, 2);
        // A first line indented by 20 from the margin.
        assert!(m.valid_first_line(0, 20, 0, 0));
        assert!(!m.valid_first_line(0, 0, 0, 0), "flush is a body line");
        assert!(m.valid_body_line(0, 0, 0, 0));
        assert!(!m.valid_body_line(0, 20, 0, 0));
    }

    #[test]
    fn a_right_model_measures_from_the_right_margin() {
        let m = ParagraphModel::new(Right, 0, 20, 0, 2);
        assert!(m.valid_first_line(0, 0, 20, 0), "right-indented first line");
        assert!(m.valid_body_line(0, 0, 0, 0));
    }

    #[test]
    fn a_centered_model_wants_equal_indents() {
        let m = ParagraphModel::new(Center, 0, 0, 0, 3);
        assert!(m.valid_body_line(0, 10, 10, 0));
        assert!(!m.valid_body_line(0, 10, 30, 0));
    }

    #[test]
    fn flush_models_have_matching_indents() {
        assert!(ParagraphModel::new(Left, 0, 0, 0, 0).is_flush());
        assert!(
            !ParagraphModel::new(Left, 0, 20, 0, 0).is_flush(),
            "indented"
        );
        assert!(!ParagraphModel::new(Center, 0, 0, 0, 0).is_flush());
    }

    #[test]
    fn comparable_models_agree_on_their_whitespace() {
        let a = ParagraphModel::new(Left, 0, 20, 0, 4);
        let b = ParagraphModel::new(Left, 0, 21, 0, 4);
        assert!(a.comparable(&b), "within the quarter tolerance");
        let c = ParagraphModel::new(Right, 0, 20, 0, 4);
        assert!(!a.comparable(&c), "different justification");
        // Centered and unknown models are comparable to their own kind.
        assert!(
            ParagraphModel::new(Center, 0, 0, 0, 0)
                .comparable(&ParagraphModel::new(Center, 5, 5, 5, 5))
        );
    }

    #[test]
    fn a_model_prints_itself() {
        let m = ParagraphModel::new(Left, 0, 20, 0, 0);
        assert_eq!(
            m.to_string(),
            "margin: 0, first_indent: 20, body_indent: 0, alignment: LEFT"
        );
    }
}
