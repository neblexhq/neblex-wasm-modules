//! The page-segmentation wiring that belongs to ccmain: getting the rule lines
//! out of the page image before the layout analysis proper, which is
//! `Tesseract::SetupPageSegAndDetectOrientation`'s first step
//! (ccmain/pagesegmain.cpp:277).
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::pix::binary::PixBinary;
use crate::textord::tabvector::TabVector;

/// `LineFinder::FindAndRemoveLines` as `SetupPageSegAndDetectOrientation` calls
/// it (pagesegmain.cpp:287): find the rule and separator lines in the page
/// image, take them (and their joins and residue) out of it, and drop the
/// vertical lines unless the page segmentation mode enables column finding.
///
/// Returns the vertical and horizontal rule lines and the summed vertical
/// direction the finds imply.
pub fn find_and_remove_rule_lines(
    resolution: i32,
    col_find_enabled: bool,
    pix_binary: &mut PixBinary,
) -> (Vec<TabVector>, Vec<TabVector>, i32, i32) {
    let (mut v_lines, h_lines, vertical_x, vertical_y) =
        crate::textord::linefind::find_and_remove_lines(resolution, pix_binary);
    if !col_find_enabled {
        // Without column finding the vertical lines are not needed.
        v_lines.clear();
    }
    (v_lines, h_lines, vertical_x, vertical_y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_page_yields_no_lines() {
        let mut pix = PixBinary::new(120, 80);
        let (v_lines, h_lines, vertical_x, vertical_y) =
            find_and_remove_rule_lines(300, true, &mut pix);
        assert!(v_lines.is_empty());
        assert!(h_lines.is_empty());
        assert_eq!((vertical_x, vertical_y), (0, 1), "the default vertical");
    }

    #[test]
    fn the_vertical_lines_are_dropped_without_column_finding() {
        // A tall thin line: the line finder should see it as a candidate.
        let mut pix = PixBinary::new(400, 600);
        for y in 0..600 {
            for x in 200..206 {
                pix.set(x, y);
            }
        }
        let mut with_columns = pix.clone();
        let (v_lines, _, _, _) = find_and_remove_rule_lines(300, true, &mut with_columns);
        let mut without_columns = pix.clone();
        let (dropped, _, _, _) = find_and_remove_rule_lines(300, false, &mut without_columns);
        assert!(dropped.is_empty(), "vertical lines are dropped");
        // Whatever the finder decides about this stripe, the rule holds.
        assert!(v_lines.len() >= dropped.len());
    }
}
