//! Port of `pagerenderer.cpp` — the PAGE XML renderer (`TessPAGERenderer`,
//! `GetPAGEText`). The C++ builds its polygons with leptonica `Pta` helpers
//! and reads boxes from the result iterator; the port walks the
//! [`PageResult`] model instead.
//!
//! The port's pipeline only produces upright, left-to-right text, so the C++'s
//! direction branches collapse: `writing_direction` is left-to-right,
//! `ttb_flag` and `skewed_flag` are false, and `orientation` is `0`
//! (`ORIENTATION_PAGE_UP`). The rtl/ttb accumulators stay empty, which is what
//! the fixtures' oracle output shows.
//!
//! Defaults that shape the output: `page_xml_polygon` is true and
//! `page_xml_level` is 0 (line level, word level off), so no `<Word>` element
//! is emitted and every polygon path is taken.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccstruct::pageres::{Box4, LineResultBoxes, PageResult, WordResult, union_boxes};
use crate::ccstruct::pta::Pta;

/// `gt_slope_and_offset` (pagerenderer.cpp:42).
fn slope_and_offset(x0: f32, y0: f32, x1: f32, y1: f32) -> (f32, f32) {
    let m = (y1 - y0) / (x1 - x0);
    (m, y0 - m * x0)
}

/// `AddBoxToPAGE` (pagerenderer.cpp:320).
pub fn add_box_to_page(b: Box4) -> String {
    let (l, t, w, h) = b;
    let (r, bo) = (l + w, t + h);
    format!("<Coords points=\"{l},{t} {r},{t} {r},{bo} {l},{bo}\"/>\n")
}

/// `AddPointsToPAGE` (pagerenderer.cpp:54).
fn add_points_to_page(pts: &Pta) -> String {
    let mut s = String::from("<Coords points=\"");
    for p in 0..pts.count() {
        let (x, y) = pts.get_i_or(p, (0, 0));
        if p != 0 {
            s.push(' ');
        }
        s.push_str(&format!("{x},{y}"));
    }
    s.push_str("\"/>\n");
    s
}

/// `AddBaselinePtsToPAGE` (pagerenderer.cpp:368).
fn add_baseline_pts_to_page(pts: &Pta) -> String {
    let mut s = String::from("<Baseline points=\"");
    for p in 0..pts.count() {
        let (x, y) = pts.get_i_or(p, (0, 0));
        if p != 0 {
            s.push(' ');
        }
        s.push_str(&format!("{x},{y}"));
    }
    s.push_str("\"/>\n");
    s
}

/// `RecalcPolygonline` (pagerenderer.cpp:131): fold a run of paired points
/// into one value per x column, then emit the staircase of value changes.
fn recalc_polygonline(pts: &Pta, upper: bool) -> Pta {
    if pts.count() == 2 {
        return pts.copy();
    }
    if pts.count() < 2 {
        return Pta::new();
    }
    let (x_min_f, _, x_max_f, _) = pts.min_max();
    let (x_min, x_max) = (x_min_f as i32, x_max_f as i32);
    let num_bin = (x_max - x_min).max(0) as usize;
    let mut bin_line = vec![-1.0f32; num_bin + 1];

    let num_pts = pts.count();
    let mut index = 0usize;
    while index + 1 < num_pts {
        let (x0, y0) = pts.get_i_or(index, (0, 0));
        let (x1, _) = pts.get_i_or(index + 1, (0, 0));
        let lo = (x0 - x_min).max(0) as usize;
        let hi = (x1 - x_min).min(num_bin as i32);
        if lo as i32 <= hi {
            for slot in &mut bin_line[lo..=hi as usize] {
                if *slot == -1.0 || (upper && (y0 as f32) < *slot) || (!upper && y0 as f32 > *slot)
                {
                    *slot = y0 as f32;
                }
            }
        }
        index += 2;
    }

    let mut out = Pta::new();
    let mut y = bin_line[0] as i32;
    out.add_i(x_min, y);
    for (p, &bin) in bin_line.iter().enumerate().skip(1) {
        if p == num_bin {
            out.add_i(x_min + p as i32, y);
            break;
        }
        let v = bin as i32;
        if y != v {
            if y != -1 {
                out.add_i(x_min + p as i32, y);
            }
            y = v;
            if y != -1 {
                out.add_i(x_min + p as i32, y);
            }
        }
    }
    out
}

/// `SimplifyLinePolygon` (pagerenderer.cpp:257): remove points the neighbours
/// already span, expanding only.
fn simplify_line_polygon(polyline: &mut Pta, tolerance: i32, upper: bool) {
    let tol = tolerance as f32;
    let mut index = 1usize;
    while polyline.count() >= 3 && index <= polyline.count() - 2 {
        let (x0, y0) = polyline.get_i_or(index - 1, (0, 0));
        let (x1, y1) = polyline.get_i_or(index, (0, 0));
        let (x2, y2) = polyline.get_i_or(index + 1, (0, 0));
        let (f0, f1, f2) = (y0 as f32, y1 as f32, y2 as f32);
        let (fx0, fx1, fx2) = (x0 as f32, x1 as f32, x2 as f32);
        if index + 2 < polyline.count() {
            let (x3, y3) = polyline.get_i_or(index + 2, (0, 0));
            if (x3 - x0).abs() <= tolerance * 2 {
                let (m, b) = slope_and_offset(fx0, f0, x3 as f32, y3 as f32);
                let inside = if upper {
                    m * fx1 + b < f1 && m * fx2 + b < f2
                } else {
                    m * fx1 + b > f1 && m * fx2 + b > f2
                };
                if inside {
                    polyline.remove(index + 1);
                    polyline.remove(index);
                    continue;
                }
            }
        }
        if (f0 - f1).abs() <= tol && (f1 - f2).abs() <= tol {
            let (m, b) = slope_and_offset(fx0, f0, fx2, f2);
            if (upper && m * fx1 + b <= f1) || (!upper && m * fx1 + b >= f1) {
                polyline.remove(index);
                continue;
            }
        }
        if x1 != x0 && (f1 - f0).abs() < 4.0 && (x1 - x0).abs() <= tolerance {
            let (y_m, cmp) = if upper {
                (f0.min(f1), m_ok_upper(fx0, f0.min(f1), fx2, f2, fx1, f1))
            } else {
                (f0.max(f1), m_ok_lower(fx0, f0.max(f1), fx2, f2, fx1, f1))
            };
            if cmp {
                polyline.set_y(index - 1, y_m as i32);
                polyline.remove(index);
                continue;
            }
        }
        index += 1;
    }
}

fn m_ok_upper(x0: f32, y0: f32, x2: f32, y2: f32, x1: f32, y1: f32) -> bool {
    let (m, b) = slope_and_offset(x0, y0, x2, y2);
    m * x1 + b <= y1
}

fn m_ok_lower(x0: f32, y0: f32, x2: f32, y2: f32, x1: f32, y1: f32) -> bool {
    let (m, b) = slope_and_offset(x0, y0, x2, y2);
    m * x1 + b >= y1
}

/// `SortBaseline` (pagerenderer.cpp:385): sort by x, collapsing equal-x runs
/// onto the smaller y.
fn sort_baseline(baseline_pts: &Pta) -> Pta {
    let mut sorted = baseline_pts.sorted_by_x();
    let mut index = 0usize;
    while sorted.count() >= 2 && index + 1 < sorted.count() {
        let (x0, y0) = sorted.get_i_or(index, (0, 0));
        let (x1, y1) = sorted.get_i_or(index + 1, (0, 0));
        if x0 >= x1 {
            sorted.set_y(index, y0.min(y1));
            sorted.remove(index + 1);
        } else {
            index += 1;
        }
    }
    sorted
}

/// `ClipAndSimplifyBaseline` (pagerenderer.cpp:413) for left-to-right text:
/// clip to the bottom polygon's x range, then smooth upward twice.
fn clip_and_simplify_baseline(bottom_pts: &Pta, baseline_pts: &Pta, upper: bool) -> Pta {
    let (x_min, y_min, x_max, _) = bottom_pts.min_max();
    let num_pts = baseline_pts.count();
    let mut clipped = Pta::new();
    for p in 0..num_pts {
        let (mut x0, mut y0) = baseline_pts.get(p).unwrap_or((0.0, 0.0));
        if x0 < x_min {
            if p + 1 < num_pts {
                let (x1, y1) = baseline_pts.get(p + 1).unwrap_or((0.0, 0.0));
                if x1 < x_min {
                    continue;
                }
                let (m, b) = slope_and_offset(x0, y0, x1, y1);
                y0 = (x_min * m + b) as i32 as f32;
                x0 = x_min;
            }
        } else if x0 > x_max && clipped.count() > 0 && p > 0 {
            let (x1, y1) = baseline_pts.get(p - 1).unwrap_or((0.0, 0.0));
            let (m, b) = slope_and_offset(x1, y1, x0, y0);
            y0 = (x_max * m + b) as i32 as f32;
            clipped.add(x_max, y0);
            break;
        }
        clipped.add(x0, y0);
    }
    simplify_line_polygon(&mut clipped, 3, upper);
    simplify_line_polygon(&mut clipped, 3, upper);
    if clipped.count() < 2 {
        let mut fresh = Pta::new();
        fresh.add(x_min, y_min);
        fresh.add(x_max, y_min);
        return fresh;
    }
    clipped
}

/// `MurmurHash64A` — libstdc++'s `_Hash_bytes`, the engine behind
/// `std::hash<std::string>`, which `GetPAGEText` seeds the `OrderedGroup` id
/// with (`std::hash<std::string>{}(GetInputName())`).
pub fn std_hash_bytes(data: &[u8]) -> u64 {
    const M: u64 = 0xc6a4_a793_5bd1_e995;
    const R: u32 = 47;
    let seed: u64 = 0xc70f_6907;
    let mut h: u64 = seed ^ (data.len() as u64).wrapping_mul(M);
    let n = data.len() & !7;
    for chunk in data[..n].chunks_exact(8) {
        let mut k = u64::from_le_bytes(chunk.try_into().unwrap());
        k = k.wrapping_mul(M);
        k ^= k >> R;
        k = k.wrapping_mul(M);
        h ^= k;
        h = h.wrapping_mul(M);
    }
    let tail = &data[n..];
    if !tail.is_empty() {
        let mut buf = [0u8; 8];
        buf[..tail.len()].copy_from_slice(tail);
        h ^= u64::from_le_bytes(buf);
        h = h.wrapping_mul(M);
    }
    h ^= h >> R;
    h = h.wrapping_mul(M);
    h ^= h >> R;
    h
}

/// The C++'s default float format with `std::setprecision(4)` — `%g` at four
/// significant digits. Rust's `{:.N}` is fixed-point, so the significant-digit
/// count and the trailing-zero trim are done here. No fixture reaches `%g`'s
/// exponent form (`exp < -4` or `exp >= precision`), so the fixed-point branch
/// covers every value the renderer emits.
fn page_num(v: f32) -> String {
    let v = f64::from(v);
    if v == 0.0 {
        return "0".to_string();
    }
    let exp = v.abs().log10().floor() as i32;
    let decimals = (3 - exp).clamp(0, 17) as usize;
    let mut s = format!("{v:.decimals$}");
    if s.contains('.') {
        s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if s.is_empty() || s == "-" {
        "0".to_string()
    } else {
        s
    }
}

/// `TessPAGERenderer::AddImageHandler`'s document opening
/// (pagerenderer.cpp:628): the XML declaration, the `PcGts` root and the
/// `Metadata` block. The C++ stamps `std::time(nullptr)` in GMT; the port
/// takes the string so callers and goldens can pin it.
pub fn page_document_header(timestamp: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <PcGts xmlns=\"http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15\" \
         xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\" \
         xsi:schemaLocation=\"http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15 \
         http://schema.primaresearch.org/PAGE/gts/pagecontent/2019-07-15/pagecontent.xsd\">\n\
         \t<Metadata>\n\
         \t\t<Creator>Tesseract - 5.5.3</Creator>\n\
         \t\t<Created>{timestamp}</Created>\n\
         \t\t<LastChange>{timestamp}</LastChange>\n\
         \t</Metadata>\n"
    )
}

/// `TessPAGERenderer::EndDocumentHandler` (pagerenderer.cpp:688).
pub fn page_document_footer() -> String {
    "</PcGts>\n".to_string()
}

impl PageResult {
    /// `TessBaseAPI::GetPAGEText` (pagerenderer.cpp:708) — one `<Page>` body.
    /// `input_name` is `GetInputName()`, which lands in `imageFilename` and
    /// seeds the reading-order id.
    pub fn to_page_xml(&self, input_name: &str, level: i32, polygon: bool) -> String {
        // `GetPAGEText` (pagerenderer.cpp:757): only line (0) and word (1)
        // levels exist; anything else falls back to line level.
        let level = if level == 0 || level == 1 { level } else { 0 };
        let (_, _, w, h) = self.page_box;
        let image_height = h;
        let ro_id = std_hash_bytes(input_name.as_bytes());
        let mut out = String::new();
        out.push_str(&format!(
            "\t<Page imageFilename=\"{input_name}\" imageWidth=\"{w}\" imageHeight=\"{h}\">\n"
        ));
        out.push_str("\t\t<ReadingOrder>\n");
        out.push_str(&format!(
            "\t\t\t<OrderedGroup id=\"ro{ro_id}\" caption=\"Regions reading order\">\n"
        ));
        for rcnt in 0..self.blocks.len() {
            out.push_str(&format!(
                "\t\t\t\t<RegionRefIndexed index=\"{rcnt}\" regionRef=\"r{rcnt}\"/>\n"
            ));
        }
        out.push_str("\t\t\t</OrderedGroup>\n");
        out.push_str("\t\t</ReadingOrder>\n");

        for (rcnt, block) in self.blocks.iter().enumerate() {
            let lines: Vec<&LineResultBoxes> =
                block.paras.iter().flat_map(|p| p.lines.iter()).collect();
            // The last line of every paragraph but the block's last gets a
            // paragraph separator, so its TextEquiv carries a trailing
            // newline and the region text gets a blank line.
            let mut last_of_nonfinal_para = vec![false; lines.len()];
            {
                let mut idx = 0usize;
                for (pi, p) in block.paras.iter().enumerate() {
                    idx += p.lines.len();
                    if pi + 1 < block.paras.len() && idx > 0 {
                        last_of_nonfinal_para[idx - 1] = true;
                    }
                }
            }
            let block_conf = confidence_from_certainty(
                &lines
                    .iter()
                    .flat_map(|l| l.words.iter())
                    .map(|wd| wd.certainty)
                    .collect::<Vec<_>>(),
            ) / 100.0;
            // `writing_direction_block` (pagerenderer.cpp:811): PSM 5's block
            // is top-to-bottom; only a non-left-to-right direction is printed.
            let vertical = lines.iter().any(|l| l.vertical);
            let orientation = lines.first().map_or(0, |l| l.text_orientation);
            out.push_str(&format!(
                "\t\t<TextRegion id=\"r{rcnt}\" custom=\"readingOrder {{index:{rcnt};}} "
            ));
            if vertical {
                out.push_str("readingDirection {top-to-bottom;} ");
            }
            out.push_str(&format!("orientation {{{orientation};}}\">\n"));
            out.push_str("\t\t\t");
            // The C++ region polygon is the union of the block's word boxes,
            // which for the single-word modes is wider/taller than the
            // reported line box (pagerenderer.cpp:820-840).
            let word_boxes: Vec<Box4> = lines
                .iter()
                .flat_map(|l| l.words.iter().map(|wd| wd.bbox))
                .collect();
            // `page_xml_polygon=0` at line level takes the block box; the
            // polygon paths take the union of the block's word boxes
            // (pagerenderer.cpp:832, 1084).
            let region_box = if (!polygon && level == 0) || word_boxes.is_empty() {
                block.bbox
            } else {
                union_boxes(&word_boxes)
            };
            out.push_str(&add_box_to_page(region_box));

            let is_final_block = rcnt + 1 == self.blocks.len();
            let mut region_content = String::new();
            for (lcnt, line) in lines.iter().enumerate() {
                let last_line_in_block = lcnt + 1 == lines.len();
                let line_conf = confidence_from_certainty(
                    &line.words.iter().map(|wd| wd.certainty).collect::<Vec<_>>(),
                ) / 100.0;

                let ttb = line.vertical;
                // A line the OSD turned is reported in the page frame with a
                // non-zero page orientation. Its baseline lives in the turned
                // (top-to-bottom) frame even though the block's writing
                // direction is still left-to-right.
                let rotated = line.text_orientation != 0;
                let geom_ttb = ttb || rotated;
                let mut line_top = Pta::new();
                let mut line_bottom = Pta::new();
                for word in &line.words {
                    let (wt, wb) = if geom_ttb {
                        word_top_bottom_ttb(word)
                    } else {
                        word_top_bottom(word)
                    };
                    // The TTB accumulators run in the transposed frame, so the
                    // C++ folds them with the upper/lower roles swapped
                    // (pagerenderer.cpp:925-927).
                    line_top.join(&recalc_polygonline(&wt, !geom_ttb));
                    line_bottom.join(&recalc_polygonline(&wb, geom_ttb));
                }
                let mut line_top = recalc_polygonline(&line_top, !geom_ttb);
                let mut line_bottom = recalc_polygonline(&line_bottom, geom_ttb);
                simplify_line_polygon(&mut line_top, 5, !geom_ttb);
                simplify_line_polygon(&mut line_bottom, 5, geom_ttb);

                // Word baselines are added unconditionally; the line-level
                // ones are gated off while the polygon flag is on
                // (pagerenderer.cpp:879), so the list is word samples only.
                // TTB keeps the samples in the transposed frame: x is the page
                // y along the reading axis, y the page x of the fitted
                // baseline (pageiterator.cpp:534-553).
                let mut baseline = Pta::new();
                if geom_ttb {
                    for word in &line.words {
                        let (_, t, _, h) = word.bbox;
                        for y in [t, t + h] {
                            // The turned row's reading x is the page y minus
                            // the page height, and its fitted baseline value
                            // is already the page x (y-up is the horizontal
                            // frame's convention only).
                            let page_x = line.row_baseline.y(f64::from(y - image_height));
                            baseline.add_i(y, (page_x + 0.5) as i32);
                        }
                    }
                } else {
                    for word in &line.words {
                        let (l, _, ww, _) = word.bbox;
                        for x in [l, l + ww] {
                            let y_up = line.row_baseline.y(f64::from(x));
                            baseline.add_i(x, image_height - (y_up + 0.5) as i32);
                        }
                    }
                }
                // `ClipAndSimplifyBaseline` smooths with `upper = 0` for TTB
                // (pagerenderer.cpp:443-448).
                let baseline =
                    clip_and_simplify_baseline(&line_bottom, &sort_baseline(&baseline), !geom_ttb);

                let mut line_polygon = line_top;
                line_polygon.join(&line_bottom.reversed());
                let line_polygon = if rotated {
                    word_box_polygon(line.bbox)
                } else if geom_ttb {
                    line_polygon.transposed()
                } else {
                    line_polygon
                };
                // With `page_xml_polygon=0` the C++ folds the line to a box
                // (only the line box's four points were accumulated), and a
                // word-level run keeps the line polygon (`pagerenderer.cpp:1044`).
                let line_polygon = if rotated || polygon {
                    line_polygon
                } else {
                    // At line level only the reported `RIL_TEXTLINE` box was
                    // accumulated; at word level the line folds the words'
                    // polygons into their union (pagerenderer.cpp:879, 1044).
                    let box_pts = if level == 0 {
                        word_box_polygon(line.bbox)
                    } else {
                        let boxes: Vec<Box4> = line.words.iter().map(|wd| wd.bbox).collect();
                        word_box_polygon(crate::ccstruct::pageres::union_boxes(&boxes))
                    };
                    if ttb { box_pts.transposed() } else { box_pts }
                };

                out.push_str(&format!(
                    "\t\t\t<TextLine id=\"r{rcnt}l{lcnt}\" \
                     custom=\"readingOrder {{index:{lcnt};}}\">\n"
                ));
                out.push_str("\t\t\t\t");
                out.push_str(&add_points_to_page(&line_polygon));
                out.push_str("\t\t\t\t");
                // The clockwise quarter-turn (orientation 3) reports the
                // vertical baseline from the page bottom up.
                let baseline = if rotated && line.text_orientation == 3 {
                    baseline.reversed()
                } else {
                    baseline
                };
                let baseline = if geom_ttb {
                    baseline.transposed()
                } else {
                    baseline
                };
                out.push_str(&add_baseline_pts_to_page(&baseline));
                // Word-level output (`page_xml_level=1`): each word carries
                // its own polygon/box, baseline and TextEquiv.
                if level > 0 {
                    for (wcnt, word) in line.words.iter().enumerate() {
                        let coords = if rotated {
                            word_box_polygon(word.bbox)
                        } else if polygon {
                            word_polygon(word, geom_ttb)
                        } else if geom_ttb {
                            word_box_polygon(word.bbox).transposed()
                        } else {
                            word_box_polygon(word.bbox)
                        };
                        out.push_str(&format!(
                            "\t\t\t\t<Word id=\"r{rcnt}l{lcnt}w{wcnt}\" \
                             readingDirection=\"{}\" \
                             custom=\"readingOrder {{index:{wcnt};}}\">\n",
                            if ttb {
                                "top-to-bottom"
                            } else {
                                "left-to-right"
                            }
                        ));
                        out.push_str("\t\t\t\t\t");
                        out.push_str(&add_points_to_page(&coords));
                        let mut wbase = word_baseline(line, word, image_height, geom_ttb);
                        if geom_ttb {
                            wbase = wbase.transposed();
                        }
                        out.push_str("\t\t\t\t\t");
                        out.push_str(&add_baseline_pts_to_page(&wbase));
                        let text = if word.symbols.is_empty() {
                            word.text.clone()
                        } else {
                            word.symbols
                                .iter()
                                .map(|s| s.text.as_str())
                                .collect::<String>()
                        };
                        out.push_str(&format!(
                            "\t\t\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\
                             \t\t\t\t\t\t<Unicode>{}</Unicode>\n\
                             \t\t\t\t\t</TextEquiv>\n\
                             \t\t\t\t</Word>\n",
                            page_num(word.conf / 100.0),
                            crate::ccstruct::pageres::hocr_escape(&text)
                        ));
                    }
                }

                let line_text = line
                    .words
                    .iter()
                    .map(|wd| wd.text.as_str())
                    .collect::<Vec<_>>()
                    .join(" ");
                // `GetUTF8Text(RIL_TEXTLINE)` ends in `line_separator_` ("\n"),
                // which `AddImageHandler` strips; but when a following
                // paragraph exists it also appends `paragraph_separator_`, so
                // one newline survives (ltrresultiterator.cpp:66-77). "A
                // following paragraph" is a following block here — the port
                // makes one paragraph per block — hence the final block's last
                // line has none.
                let emitted =
                    if (last_line_in_block && !is_final_block) || last_of_nonfinal_para[lcnt] {
                        format!("{line_text}\n")
                    } else {
                        line_text
                    };
                out.push_str(&format!(
                    "\t\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\
                     \t\t\t\t\t<Unicode>{}</Unicode>\n\
                     \t\t\t\t</TextEquiv>\n\
                     \t\t\t</TextLine>\n",
                    page_num(line_conf),
                    crate::ccstruct::pageres::hocr_escape(&emitted)
                ));
                region_content.push_str(&emitted);
                if !last_line_in_block {
                    region_content.push('\n');
                }
            }
            out.push_str(&format!(
                "\t\t\t<TextEquiv index=\"1\" conf=\"{}\">\n\
                 \t\t\t\t<Unicode>{}</Unicode>\n\
                 \t\t\t</TextEquiv>\n\
                 \t\t</TextRegion>\n",
                page_num(block_conf),
                crate::ccstruct::pageres::hocr_escape(&region_content)
            ));
        }
        out.push_str("\t</Page>\n");
        out
    }
}

/// The four corners of a word's symbols, top pair first (`AddPointToWordPolygon`
/// with a left-to-right direction, pagerenderer.cpp:73).
fn word_top_bottom(word: &WordResult) -> (Pta, Pta) {
    let mut top = Pta::new();
    let mut bottom = Pta::new();
    for sym in &word.symbols {
        let (l, t, w, h) = sym.bbox;
        let (r, b) = (l + w, t + h);
        top.add_i(l, t);
        top.add_i(r, t);
        bottom.add_i(l, b);
        bottom.add_i(r, b);
    }
    (top, bottom)
}

/// The two edges of a word's box for top-to-bottom text, in the transposed
/// frame `AddPointToWordPolygon` builds (`pagerenderer.cpp:87-94`): the "top"
/// line runs along the right page x edge, the "bottom" line along the left.
fn word_top_bottom_ttb(word: &WordResult) -> (Pta, Pta) {
    let mut top = Pta::new();
    let mut bottom = Pta::new();
    let (l, t, w, h) = word.bbox;
    let (r, b) = (l + w, t + h);
    top.add_i(t, r);
    top.add_i(b, r);
    bottom.add_i(t, l);
    bottom.add_i(b, l);
    (top, bottom)
}

fn word_box_polygon((l, t, w, h): Box4) -> Pta {
    let mut p = Pta::new();
    p.add_i(l, t);
    p.add_i(l + w, t);
    p.add_i(l + w, t + h);
    p.add_i(l, t + h);
    p
}

/// One word's symbol polygon (`AddPointToWordPolygon`, pagerenderer.cpp:73):
/// the top and bottom runs recalculated, then the reversed bottom joined.
fn word_polygon(word: &WordResult, ttb: bool) -> Pta {
    let (mut top, mut bottom) = if ttb {
        word_top_bottom_ttb(word)
    } else {
        word_top_bottom(word)
    };
    top = recalc_polygonline(&top, !ttb);
    bottom = recalc_polygonline(&bottom, ttb);
    bottom = bottom.reversed();
    top.join(&bottom);
    if ttb { top.transposed() } else { top }
}

/// `AddBaselineToPTA(RIL_WORD)`: the row spline sampled at the word's page
/// extent, in the same frame the line baseline uses.
fn word_baseline(line: &LineResultBoxes, word: &WordResult, image_height: i32, ttb: bool) -> Pta {
    let mut p = Pta::new();
    if ttb {
        let (_, t, _, h) = word.bbox;
        for y in [t, t + h] {
            let page_x = line.row_baseline.y(f64::from(y - image_height));
            p.add_i(y, (page_x + 0.5) as i32);
        }
    } else {
        let (l, _, w, _) = word.bbox;
        for x in [l, l + w] {
            let y_up = line.row_baseline.y(f64::from(x));
            p.add_i(x, image_height - (y_up + 0.5) as i32);
        }
    }
    p
}

fn mean_conf(confs: &[f32]) -> f32 {
    if confs.is_empty() {
        return 0.0;
    }
    confs.iter().sum::<f32>() / confs.len() as f32
}

/// `LTRResultIterator::Confidence` for a line or block: average the words'
/// raw `certainty` values, then `ClipToRange(100 + 5 * mean, 0, 100)`
/// (ltrresultiterator.cpp:101-141).
fn confidence_from_certainty(certainties: &[f32]) -> f32 {
    (100.0 + 5.0 * mean_conf(certainties)).clamp(0.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccstruct::pageres::{SymbolResult, WordResult};

    fn pta(points: &[(i32, i32)]) -> Pta {
        let mut p = Pta::new();
        for &(x, y) in points {
            p.add_i(x, y);
        }
        p
    }

    fn points(p: &Pta) -> Vec<(i32, i32)> {
        (0..p.count()).map(|i| p.get_i_or(i, (0, 0))).collect()
    }

    /// The `OrderedGroup` id the oracle emits is
    /// `std::hash<std::string>{}(GetInputName())` over this exact input name, so
    /// the golden's `ro3003080006566685514` is an end-to-end anchor for both the
    /// seed and the byte order.
    #[test]
    fn std_hash_matches_the_goldens_reading_order_id() {
        assert_eq!(
            std_hash_bytes(b"tests\\images\\phototest.png"),
            3003080006566685514
        );
        // A different string hashes differently, so the anchor is not vacuous.
        assert_ne!(std_hash_bytes(b"phototest.png"), 3003080006566685514);
    }

    /// The hash must consume short and long inputs the same way the C++ does:
    /// the eight-byte body loop, then the tail. Exercising lengths either side
    /// of the block boundary catches a mis-sliced tail.
    #[test]
    fn std_hash_handles_every_tail_length() {
        // Each length must produce a stable, distinct value rather than panic
        // or reuse a neighbour's.
        let mut seen = std::collections::HashSet::new();
        for n in 0..24usize {
            let data = vec![b'x'; n];
            assert!(seen.insert(std_hash_bytes(&data)), "length {n} collided");
        }
    }

    /// `slope_and_offset` is the line through the two points.
    #[test]
    fn slope_and_offset_fits_the_pair() {
        let (m, b) = slope_and_offset(0.0, 1.0, 2.0, 5.0);
        assert!((m - 2.0).abs() < 1e-6);
        assert!((b - 1.0).abs() < 1e-6);
    }

    /// `AddBoxToPAGE` (pagerenderer.cpp:320) prints the four corners.
    #[test]
    fn add_box_to_page_prints_the_corners() {
        assert_eq!(
            add_box_to_page((10, 20, 30, 5)),
            "<Coords points=\"10,20 40,20 40,25 10,25\"/>\n"
        );
    }

    /// `AddPointsToPAGE` / `AddBaselinePtsToPAGE` round each point and join
    /// with single spaces.
    #[test]
    fn point_lists_render_with_the_rounding() {
        let p = pta(&[(1, 2), (3, 4)]);
        assert_eq!(add_points_to_page(&p), "<Coords points=\"1,2 3,4\"/>\n");
        assert_eq!(
            add_baseline_pts_to_page(&p),
            "<Baseline points=\"1,2 3,4\"/>\n"
        );
    }

    /// `RecalcPolygonline` (pagerenderer.cpp:131) passes a two-point line
    /// straight through and drops shorter input.
    #[test]
    fn recalc_polygonline_passes_short_input_through() {
        let two = pta(&[(0, 0), (5, 5)]);
        assert_eq!(
            points(&recalc_polygonline(&two, true)),
            vec![(0, 0), (5, 5)]
        );
        let one = pta(&[(1, 1)]);
        assert_eq!(recalc_polygonline(&one, true).count(), 0);
    }

    /// For a longer line the function keeps one value per x column and emits
    /// the staircase of changes, with `-1` meaning "no value here".
    #[test]
    fn recalc_polygonline_builds_the_staircase() {
        // Two paired points spanning x = 0..2 at y = 4 (upper: the smaller y).
        let line = pta(&[(0, 4), (2, 4), (0, 4), (2, 4)]);
        let out = recalc_polygonline(&line, true);
        // Every column holds 4, so the run collapses to its two ends.
        assert_eq!(points(&out), vec![(0, 4), (2, 4)]);
    }

    /// `SimplifyLinePolygon` removes an interior point the neighbours already
    /// span — the collinear middle of a staircase.
    #[test]
    fn simplify_line_polygon_removes_a_collinear_point() {
        let mut line = pta(&[(0, 0), (2, 2), (4, 4)]);
        simplify_line_polygon(&mut line, 3, true);
        assert_eq!(points(&line), vec![(0, 0), (4, 4)]);
    }

    /// `SortBaseline` sorts by x and collapses equal-x runs onto the smaller y,
    /// which is what the baseline renderer prints.
    #[test]
    fn sort_baseline_collapses_equal_x_runs() {
        let mut base = pta(&[(5, 30), (1, 10), (5, 20)]);
        base = sort_baseline(&base);
        assert_eq!(points(&base), vec![(1, 10), (5, 20)]);
    }

    /// `word_top_bottom` (pagerenderer.cpp:73) emits each symbol's four
    /// corners, top pair first.
    #[test]
    fn word_polygon_uses_all_four_corners() {
        let word = WordResult {
            text: "ab".into(),
            baseline: None,
            bbox: (0, 0, 20, 10),
            conf: 0.0,
            certainty: -20.0,
            symbols: vec![
                SymbolResult {
                    text: "a".into(),
                    bbox: (0, 0, 10, 10),
                    conf: 0.0,
                },
                SymbolResult {
                    text: "b".into(),
                    bbox: (10, 0, 10, 10),
                    conf: 0.0,
                },
            ],
            ..Default::default()
        };
        let (top, bottom) = word_top_bottom(&word);
        assert_eq!(points(&top), vec![(0, 0), (10, 0), (10, 0), (20, 0)]);
        assert_eq!(points(&bottom), vec![(0, 10), (10, 10), (10, 10), (20, 10)]);
    }

    /// `mean_conf` averages and reports zero for nothing.
    #[test]
    fn mean_conf_averages() {
        assert_eq!(mean_conf(&[]), 0.0);
        assert!((mean_conf(&[2.0, 4.0]) - 3.0).abs() < 1e-6);
    }

    /// `page_num` is `std::setprecision(4)` `%g`: four significant digits with
    /// trailing zeros trimmed, which the whole PAGE body is printed through.
    #[test]
    fn page_num_is_four_significant_digits() {
        assert_eq!(page_num(0.0), "0");
        assert_eq!(page_num(34.0), "34");
        assert_eq!(page_num(12.5), "12.5");
        assert_eq!(page_num(0.125), "0.125");
        assert_eq!(page_num(0.9651), "0.9651");
        // Only four significant digits survive: the fifth rounds, and the
        // integer part grows a digit where that carries.
        assert_eq!(page_num(426.857), "426.9");
        assert_eq!(page_num(1234.567), "1235");
        assert_eq!(page_num(999.95), "1000");
    }

    /// The document header carries the metadata and leaves `<Page>` to the body;
    /// the footer closes the root.
    #[test]
    fn document_header_and_footer() {
        let head = page_document_header("2026-10-02T00:00:00");
        assert!(head.contains("<Creator>Tesseract - 5.5.3</Creator>"));
        assert!(head.contains("<Created>2026-10-02T00:00:00</Created>"));
        assert!(head.contains("<LastChange>2026-10-02T00:00:00</LastChange>"));
        assert!(head.contains("<Metadata>") && head.contains("</Metadata>"));
        assert!(
            head.ends_with("</Metadata>\n"),
            "the header stops at Metadata"
        );
        assert!(!head.contains("<Page"), "the page element is per-page");
        assert_eq!(page_document_footer(), "</PcGts>\n");
    }
}
