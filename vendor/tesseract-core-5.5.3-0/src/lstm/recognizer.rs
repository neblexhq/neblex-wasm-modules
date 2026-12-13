// Port of the inference slice of src/lstm/lstmrecognizer.{h,cpp}: loading
// the LSTM component of a .traineddata (network + trailing fields + recoder
// /unicharset from mgr or inline), preprocessing a line image through the
// network, and decoding the output via the recode beam search.
//
// Training-only state (learning rates, scratch space, debug windows) and
// the WERD_RES/BLOB pipeline (M2) are not here; word extraction returns the
// lightweight ExtractedWord from the beam search.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::statistics::Stats;
use crate::ccutil::trand::TRand;
use crate::ccutil::unicharcompress::UnicharCompress;
use crate::ccutil::unicharset::Unicharset;
use crate::dict::dawg::{Dawg, SquishedDawg};
use crate::dict::runtime::{
    DawgType, Dict, NUMBER_PERM, PUNC_PERM, SYSTEM_DAWG_PERM, UserDictOptions,
};
use crate::lstm::input::prepare_pix_input;
use crate::lstm::network::Network;
use crate::lstm::networkio::NetworkIO;
use crate::lstm::recodebeam::{ExtractedWord, RecodeBeamSearch};
use crate::lstm::static_shape::LossType;
use crate::pix::imagedata::ImageData;

pub const TF_INT_MODE: i32 = 1;
pub const TF_COMPRESS_UNICHARSET: i32 = 64;

/// lstmrecognizer.cpp file-scope constants.
pub const K_DICT_RATIO: f64 = 2.25;
pub const K_CERT_OFFSET: f64 = -0.085;
/// linerec.cpp: kWorstDictCertainty / kCertaintyScale = -25 / 7.
pub const K_WORST_DICT_CERT: f64 = -25.0 / 7.0;
/// input.h kMaxInputHeight.
const K_MAX_INPUT_HEIGHT: i32 = 48;

/// `LSTMRecognizer` (inference subset).
pub struct LstmRecognizer {
    network: Network,
    pub unicharset: Unicharset,
    recoder: UnicharCompress,
    pub training_flags: i32,
    pub training_iteration: i32,
    pub sample_iteration: i32,
    pub null_char: i32,
    pub learning_rate: f32,
    pub momentum: f32,
    pub adam_beta: f32,
    /// `lstm_choice_mode` / `lstm_choice_iterations` (0 = off).
    choice_mode: i32,
    choice_iterations: i32,
    pub network_str: String,
    dict: Option<Dict>,
    randomizer: TRand,
    // Beam search lives across calls in C++ (search_); owned via a slot
    // rebuilt when recoder/dict change. Because it borrows the recoder/dict,
    // we keep it inside the recognizer as an Option built on demand.
    // (Rust self-borrowing: store indices only, rebuilt per decode —
    // allocation-free enough for line-level use in M1.)
}

impl LstmRecognizer {
    /// `lstm_choice_mode` / `lstm_choice_iterations`, read by the hOCR/ALTO
    /// choice output.
    pub fn set_choice_mode(&mut self, mode: i32, iterations: i32) {
        self.choice_mode = mode;
        self.choice_iterations = iterations;
    }

    /// `Load(mgr)` + `LoadDictionary`: full LSTM pipeline from a container.
    pub fn load(
        mgr: &crate::ccutil::tessdatamanager::TessdataManager,
    ) -> Result<Self, SerialError> {
        Self::load_with_user_dict(mgr, &UserDictOptions::default())
    }

    /// `Load(mgr)` + `LoadDictionary` with the `user_words_*` /
    /// `user_patterns_*` parameters that the CLI exposes.
    pub fn load_with_user_dict(
        mgr: &crate::ccutil::tessdatamanager::TessdataManager,
        options: &UserDictOptions,
    ) -> Result<Self, SerialError> {
        use crate::ccutil::tessdatamanager::TessdataType as Tt;
        let lstm_bytes = mgr
            .component_bytes(Tt::Lstm)
            .ok_or(SerialError::BadLength)?
            .to_vec();
        let mut fp = TFile::open_bytes(lstm_bytes);
        fp.set_swap(mgr.swap());
        let include_charsets = !mgr.is_component_available(Tt::LstmRecoder)
            || !mgr.is_component_available(Tt::LstmUnicharset);
        let mut rec = Self::deserialize(mgr, &mut fp, include_charsets)?;
        // Dictionary load is best-effort (C++ LoadDictionary: warn + dict_=nullptr
        // on failure). eng fast ships all three dawgs; failure here only
        // degrades to top-choice-only output.
        rec.dict = Self::load_lstm_dictionary(mgr, &rec.unicharset, options).ok();
        Ok(rec)
    }

    /// `DeSerialize` (runtime part; training floats read but unused).
    fn deserialize(
        mgr: &crate::ccutil::tessdatamanager::TessdataManager,
        fp: &mut TFile,
        include_charsets: bool,
    ) -> Result<Self, SerialError> {
        let network = Network::create_from_file(fp)?;
        let mut unicharset = Unicharset::new();
        if include_charsets {
            unicharset
                .load_from_file(fp)
                .map_err(|_| SerialError::BadLength)?;
        }
        let network_str = fp.deserialize_string()?;
        let training_flags: i32 = fp.deserialize_int()?;
        let training_iteration: i32 = fp.deserialize_int()?;
        let sample_iteration: i32 = fp.deserialize_int()?;
        let null_char: i32 = fp.deserialize_int()?;
        let adam_beta: f32 = fp.deserialize_int()?;
        let learning_rate: f32 = fp.deserialize_int()?;
        let momentum: f32 = fp.deserialize_int()?;
        let mut recoder = UnicharCompress::default();
        if include_charsets {
            // LoadRecoder inline.
            if training_flags & TF_COMPRESS_UNICHARSET != 0 {
                recoder = UnicharCompress::deserialize(fp)?;
                let mut code = Default::default();
                recoder.encode_unichar(0, &mut code);
                if code.at(0) != 0 {
                    return Err(SerialError::BadLength); // "Space was garbled"
                }
            } else {
                recoder.setup_passthrough(&unicharset);
            }
        }
        let mut rec = LstmRecognizer {
            network,
            unicharset,
            recoder,
            training_flags,
            training_iteration,
            sample_iteration,
            null_char,
            learning_rate,
            momentum,
            adam_beta,
            choice_mode: 0,
            choice_iterations: 5,
            network_str,
            dict: None,
            randomizer: TRand::default(),
        };
        if !include_charsets {
            rec.load_charsets(mgr)?;
        }
        Ok(rec)
    }

    /// `LoadCharsets`.
    fn load_charsets(
        &mut self,
        mgr: &crate::ccutil::tessdatamanager::TessdataManager,
    ) -> Result<(), SerialError> {
        use crate::ccutil::tessdatamanager::TessdataType as Tt;
        // The unicharset component is RAW text (C++ GetComponent then
        // load_from_file reads the file directly — no length prefix).
        let text = mgr
            .component_bytes(Tt::LstmUnicharset)
            .ok_or(SerialError::BadLength)?;
        self.unicharset
            .load(false, text)
            .map_err(|_| SerialError::BadLength)?;
        let mut fp = mgr
            .get_component(Tt::LstmRecoder)
            .ok_or(SerialError::BadLength)?;
        fp.set_swap(mgr.swap());
        self.load_recoder(&mut fp)
    }

    /// `LoadRecoder`.
    fn load_recoder(&mut self, fp: &mut TFile) -> Result<(), SerialError> {
        if self.training_flags & TF_COMPRESS_UNICHARSET != 0 {
            self.recoder = UnicharCompress::deserialize(fp)?;
            let mut code = Default::default();
            self.recoder.encode_unichar(0, &mut code);
            if code.at(0) != 0 {
                return Err(SerialError::BadLength);
            }
        } else {
            self.recoder.setup_passthrough(&self.unicharset);
            self.training_flags |= TF_COMPRESS_UNICHARSET;
        }
        Ok(())
    }

    /// `Dict::LoadLSTM(lang, mgr)` + FinishLoad for the LSTM dawgs, plus
    /// the user word/pattern tries `LoadLSTM` builds.
    fn load_lstm_dictionary(
        mgr: &crate::ccutil::tessdatamanager::TessdataManager,
        unicharset: &Unicharset,
        options: &UserDictOptions,
    ) -> Result<Dict, SerialError> {
        use crate::ccutil::tessdatamanager::TessdataType as Tt;
        let lang = mgr
            .data_file_name()
            .rsplit('/')
            .next()
            .and_then(|f| f.strip_suffix(".traineddata"))
            .unwrap_or("eng")
            .to_string();
        // `LoadDictionary` (lstmrecognizer.cpp:224-233) only resets the
        // user word/pattern params; the three traineddata DAWGs always load
        // (their `load_*_dawg` flags are not forwarded by the C++). Keep that
        // behaviour rather than exposing switches the oracle ignores.
        let mut dawgs = Vec::new();
        for (ty, dtype, perm) in [
            (Tt::LstmPuncDawg, DawgType::Punctuation, PUNC_PERM),
            (Tt::LstmSystemDawg, DawgType::Word, SYSTEM_DAWG_PERM),
            (Tt::LstmNumberDawg, DawgType::Number, NUMBER_PERM),
        ] {
            if let Some(mut fp) = mgr.get_component(ty) {
                fp.set_swap(mgr.swap());
                if let Ok(mut d) = SquishedDawg::read(&mut fp) {
                    d.dawg_type = dtype;
                    d.permuter = perm;
                    d.lang = lang.clone();
                    dawgs.push(Dawg::Squished(d));
                }
            }
        }
        // `Dict::FinishLoad` runs after the user tries are added, so a
        // traineddata with no squished dawgs can still get a dictionary from
        // `--user-words`/`--user-patterns`.
        let dict = Dict::load_lstm_with_user(dawgs, &lang, unicharset, options);
        if !dict.has_dawgs() {
            return Err(SerialError::BadLength);
        }
        Ok(dict)
    }

    /// `IsRecoding`.
    pub fn is_recoding(&self) -> bool {
        self.training_flags & TF_COMPRESS_UNICHARSET != 0
    }

    /// `SimpleTextOutput` — output loss of the network.
    pub fn simple_text_output(&self) -> bool {
        let shape = self.network.output_shape(&self.network.input_shape());
        shape.loss == LossType::Softmax
    }

    pub fn network(&self) -> &Network {
        &self.network
    }
    pub fn unicharset(&self) -> &Unicharset {
        &self.unicharset
    }
    /// `Tesseract::SetBlackAndWhitelist` (tesseractclass.cpp:527): the beam's
    /// `charset` filter reads these flags.
    pub fn set_black_and_whitelist(&mut self, blacklist: &str, whitelist: &str, unblacklist: &str) {
        self.unicharset
            .set_black_and_whitelist(blacklist, whitelist, unblacklist);
    }
    pub fn recoder(&self) -> &UnicharCompress {
        &self.recoder
    }
    pub fn dict(&self) -> Option<&Dict> {
        self.dict.as_ref()
    }
    pub fn set_dict(&mut self, d: Option<Dict>) {
        self.dict = d;
    }

    /// `SetRandomSeed`.
    fn set_random_seed(&mut self) {
        let seed = (self.sample_iteration as i64).wrapping_mul(0x10000001) as u64;
        self.randomizer.set_seed(seed);
        self.randomizer.int_rand();
    }

    /// `RecognizeLine(image_data, invert_threshold, debug, re_invert,
    /// upside_down, &scale_factor, &inputs, &outputs)`.
    ///
    /// `invert_threshold > 0` enables the auto-invert check. The 1-bpp
    /// inverse is exact (bitnot); 8-bpp invert arrives with M2.
    pub fn recognize_line_forward(
        &mut self,
        image_data: &ImageData,
        invert_threshold: f32,
        upside_down: bool,
        scale_factor: &mut f32,
        inputs: &mut NetworkIO,
        outputs: &mut NetworkIO,
    ) -> Result<(), String> {
        self.set_random_seed();
        let min_width = self.network.x_scale_factor();
        let (scaled, im_factor) =
            image_data.pre_scale(self.network.num_inputs(), K_MAX_INPUT_HEIGHT);
        *scale_factor = im_factor;
        if upside_down {
            return Err("upside_down rendering not ported".into());
        }
        if scaled.width.min(scaled.height) < min_width {
            return Err(format!(
                "Image too small to scale!! ({}x{} vs min width of {})",
                scaled.width, scaled.height, min_width
            ));
        }
        // PreparePixInput consumes an 8-bit gray pix; the line image arrives
        // 1-bpp, so convert first (pixConvertTo8: black=0, white=255 —
        // leptonica pixConvert1To8(NULL, pixs, 255, 0) with val0=255 white,
        // val1=0 black... careful: val0 is bit-0 value, val1 is bit-1=black).
        // C++ pixConvertTo8(cmapflag=FALSE) → pixConvert1To8(NULL, pixs,
        // 255, 0): bit 0 (white paper) → 255, bit 1 (ink) → 0.
        let gray = scaled.to_gray_paper255();
        // scale_factor is now the reduction factor image→coords (min_width/
        // scale_factor in C++ is computed on the ORIGINAL scale; we return
        // the same value the C++ recognizer would after its own division).
        *scale_factor = min_width as f32 / *scale_factor;
        inputs.set_int_mode(self.training_flags & TF_INT_MODE != 0);
        self.set_random_seed();
        let shape = self.network.input_shape();
        prepare_pix_input(
            &shape,
            &gray,
            inputs.int_mode(),
            &mut self.randomizer,
            inputs,
        );
        self.network.forward(inputs, &mut self.randomizer, outputs);
        if invert_threshold > 0.0 {
            let (_, pos_mean, _) = self.output_stats(outputs);
            if pos_mean < invert_threshold as f64 {
                let mut inv_inputs = NetworkIO::default();
                inv_inputs.set_int_mode(inputs.int_mode());
                self.set_random_seed();
                // C++ pixInvert runs on the scaled line pix (1-bpp) before
                // PreparePixInput converts to gray.
                let inv_inputs_pix = scaled.invert();
                let inv_gray = inv_inputs_pix.to_gray_paper255();
                let mut inv_outputs = NetworkIO::default();
                prepare_pix_input(
                    &shape,
                    &inv_gray,
                    inv_inputs.int_mode(),
                    &mut self.randomizer,
                    &mut inv_inputs,
                );
                self.network
                    .forward(&inv_inputs, &mut self.randomizer, &mut inv_outputs);
                let (_, inv_mean, _) = self.output_stats(&inv_outputs);
                if inv_mean > pos_mean {
                    *outputs = inv_outputs;
                    *inputs = inv_inputs;
                }
                // re_invert re-run: outputs already match the forward result.
            }
        }
        Ok(())
    }

    /// `OutputStats` (min/mean/sd of best non-null outputs, ×255 space).
    fn output_stats(&self, outputs: &NetworkIO) -> (f32, f64, f64) {
        const K_OUTPUT_SCALE: i32 = 127; // C++ INT8_MAX
        let mut stats = Stats::new(0, K_OUTPUT_SCALE);
        for t in 0..outputs.width() as usize {
            // The C++ calls `outputs.BestLabel(t, nullptr)`, which is the two-argument
            // overload `BestLabel(t, -1, -1, score)` (networkio.h:165-166) and therefore
            // excludes nothing — it can return the null char, which the test below then
            // skips. Passing the null char here instead would exclude it up front and
            // score the best non-null label on timesteps whose real best is the null one.
            let best = outputs.best_label(t, -1, -1, None);
            if best != self.null_char {
                stats.add(
                    (K_OUTPUT_SCALE as f64 * outputs.f_row(t)[best as usize] as f64) as i32,
                    1,
                );
            }
        }
        if stats.get_total() == 0 {
            (0.0, 0.0, 1.0)
        } else {
            (
                stats.min_bucket() as f32 / K_OUTPUT_SCALE as f32,
                stats.mean() / K_OUTPUT_SCALE as f64,
                stats.sd() / K_OUTPUT_SCALE as f64,
            )
        }
    }

    /// `invert_threshold` (tesseractclass.cpp:71) — the mean output below which
    /// `RecognizeLine` tries the inverted line as well. `linerec.cpp:251-252`
    /// passes it whenever `tessedit_do_invert` is on (its default), and zero
    /// turns the check off.
    pub const INVERT_THRESHOLD: f32 = 0.7;

    /// `RecognizeLine(...) + ExtractBestPathAsWords` — PSM 7/8/10 path.
    pub fn recognize_line(&mut self, image_data: &ImageData) -> Result<Vec<ExtractedWord>, String> {
        let mut scale_factor = 0.0f32;
        let mut inputs = NetworkIO::default();
        let mut outputs = NetworkIO::default();
        // The C++ passes the invert threshold here (linerec.cpp:252), and the
        // check it enables is what decides the reading of a page whose whole
        // content is offered as one line.
        self.recognize_line_forward(
            image_data,
            Self::INVERT_THRESHOLD,
            false,
            &mut scale_factor,
            &mut inputs,
            &mut outputs,
        )?;
        Ok(self.decode_outputs(&outputs))
    }

    /// The word search over a forward pass's outputs — shared by the binary and
    /// the 8-bit line paths.
    fn decode_outputs(&mut self, outputs: &NetworkIO) -> Vec<ExtractedWord> {
        let mut search = RecodeBeamSearch::new(
            &self.recoder,
            self.null_char,
            self.simple_text_output(),
            self.dict.as_ref(),
            &self.unicharset,
        );
        search.decode(
            outputs,
            K_DICT_RATIO,
            K_CERT_OFFSET,
            K_WORST_DICT_CERT,
            Some(&self.unicharset),
            self.choice_mode,
        );
        let mut words = search.extract_best_path_as_words(&self.unicharset);
        if self.choice_mode > 0 {
            search.finish_choices(
                &mut words,
                outputs,
                K_DICT_RATIO,
                K_CERT_OFFSET,
                K_WORST_DICT_CERT,
                &self.unicharset,
                self.choice_mode,
                self.choice_iterations,
            );
        }
        words
    }

    /// Recognize an 8-bit gray line image. The raw-line modes come through here:
    /// their line image is cut from `BestPix()`, which is the original image when
    /// it was not rescaled (textord/tesseractclass.h:240), and leptonica rescales
    /// it with an area map because the factor is far below 0.7 (scale1.c:452).
    pub fn recognize_line_from_gray(
        &mut self,
        gray: &crate::pix::gray::PixGray,
        invert_threshold: f32,
    ) -> Result<Vec<ExtractedWord>, String> {
        use crate::pix::scale::scale_gray_area_map;
        let hs = gray.height;
        let target = self.network.num_inputs();
        let im_factor = target as f32 / hs as f32;
        let scaled = scale_gray_area_map(gray, im_factor, im_factor);
        self.recognize_scaled_gray(&scaled, invert_threshold, None)
    }

    /// The network's input image height.
    pub fn input_height(&self) -> i32 {
        self.network.num_inputs()
    }

    /// `LSTMRecognizer::RecognizeLine`'s `min_width` — the network's
    /// XScaleFactor, the numerator of the line scale factor.
    pub fn x_scale_factor(&self) -> i32 {
        self.network.x_scale_factor()
    }

    /// Recognize a gray line image already scaled to the network's input height —
    /// the tail of the line path, for callers that scale the page themselves.
    pub fn recognize_scaled_gray(
        &mut self,
        scaled: &crate::pix::gray::PixGray,
        invert_threshold: f32,
        inverted: Option<&crate::pix::gray::PixGray>,
    ) -> Result<Vec<ExtractedWord>, String> {
        let min_width = self.network.x_scale_factor();
        if scaled.width.min(scaled.height) < min_width {
            return Err(format!(
                "Image too small to scale!! ({}x{} vs min width of {})",
                scaled.width, scaled.height, min_width
            ));
        }
        let shape = self.network.input_shape();
        let mut inputs = NetworkIO::default();
        let mut outputs = NetworkIO::default();
        self.set_random_seed();
        inputs.set_int_mode(self.training_flags & TF_INT_MODE != 0);
        prepare_pix_input(
            &shape,
            scaled,
            inputs.int_mode(),
            &mut self.randomizer,
            &mut inputs,
        );
        self.network
            .forward(&inputs, &mut self.randomizer, &mut outputs);
        if invert_threshold > 0.0 {
            let (_, pos_mean, _) = self.output_stats(&outputs);
            if pos_mean < invert_threshold as f64 {
                // `pixInvert(pix, pix)` runs on the 32-bpp color pix, before
                // `PreparePixInput` converts it to gray (lstmrecognizer.cpp:353-358), so a
                // color caller supplies the inverted image already converted. An 8-bpp
                // caller inverts the gray it holds, which is the same operation there.
                let mut inv_pix = crate::pix::gray::PixGray::new(scaled.width, scaled.height);
                match inverted {
                    Some(inv) => inv_pix.data.copy_from_slice(&inv.data),
                    None => {
                        for (dst, &v) in inv_pix.data.iter_mut().zip(scaled.data.iter()) {
                            *dst = 255 - v;
                        }
                    }
                }
                let mut inv_inputs = NetworkIO::default();
                inv_inputs.set_int_mode(inputs.int_mode());
                self.set_random_seed();
                let mut inv_outputs = NetworkIO::default();
                prepare_pix_input(
                    &shape,
                    &inv_pix,
                    inv_inputs.int_mode(),
                    &mut self.randomizer,
                    &mut inv_inputs,
                );
                self.network
                    .forward(&inv_inputs, &mut self.randomizer, &mut inv_outputs);
                let (_, inv_mean, _) = self.output_stats(&inv_outputs);
                if inv_mean > pos_mean {
                    outputs = inv_outputs;
                }
            }
        }
        Ok(self.decode_outputs(&outputs))
    }

    /// `LabelsViaReEncode` + `DecodeLabels` for the labels path (PSM 10
    /// text-only parity helper: per-timestep code labels → unichars).
    pub fn labels_from_outputs(&mut self, outputs: &NetworkIO) -> (Vec<i32>, Vec<usize>) {
        let mut search = RecodeBeamSearch::new(
            &self.recoder,
            self.null_char,
            self.simple_text_output(),
            self.dict.as_ref(),
            &self.unicharset,
        );
        // LabelsViaReEncode passes dict_ratio=1, cert_offset=0,
        // worst_dict_cert=kMinCertainty, charset=nullptr.
        use crate::lstm::networkio::K_MIN_CERTAINTY;
        search.decode(outputs, 1.0, 0.0, K_MIN_CERTAINTY as f64, None, 0);
        search.extract_best_path_as_labels()
    }

    /// `DecodeLabel` over the label stream (recoding path), returning text.
    pub fn decode_labels(&self, labels: &[i32]) -> String {
        let mut result = String::new();
        let mut start = 0usize;
        while start < labels.len() {
            if labels[start] == self.null_char {
                start += 1;
                continue;
            }
            let (_end, text) = self.decode_label(labels, start);
            result.push_str(&text);
            start = _end;
        }
        result
    }

    /// `DecodeLabel` — returns (end index, decoded text of the label run).
    pub fn decode_label(&self, labels: &[i32], start: usize) -> (usize, String) {
        let end = start + 1;
        if self.is_recoding() {
            let mut code = crate::ccutil::unicharcompress::RecodedCharId::default();
            if labels[start] == self.null_char {
                code.set(0, self.null_char);
                return (end, String::new()); // "<null>"; decoded INVALID
            }
            let mut index = start;
            while index < labels.len() && code.length() < 9 {
                code.set(code.length() as usize, labels[index]);
                index += 1;
                while index < labels.len() && labels[index] == self.null_char {
                    index += 1;
                }
                let uni_id = self.recoder.decode_unichar(&code);
                if uni_id != -1
                    && (index == labels.len()
                        || code.length() == 9
                        || self.recoder.is_valid_first_code(labels[index]))
                {
                    let text = if uni_id == 0 {
                        " ".to_string()
                    } else {
                        String::from_utf8_lossy(self.unicharset.id_to_unichar(uni_id)).into_owned()
                    };
                    return (index, text);
                }
            }
            (end, "<Undecodable>".into())
        } else {
            let id = labels[start];
            let text = if id == self.null_char {
                String::new()
            } else if id == 0 {
                " ".into()
            } else {
                String::from_utf8_lossy(self.unicharset.id_to_unichar(id)).into_owned()
            };
            (end, text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::tessdatamanager::{TessdataManager, TessdataType};
    use std::path::Path;

    fn eng_manager() -> Option<TessdataManager> {
        let trained =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.oracle/tessdata/eng.traineddata");
        if !trained.exists() {
            eprintln!("skip: run tools/build-oracle.sh first");
            return None;
        }
        let bytes = std::fs::read(&trained).unwrap();
        Some(TessdataManager::load_mem_buffer("eng.traineddata", &bytes).unwrap())
    }

    /// An empty LSTM component is an error, not a panic: the C++ answers the
    /// same way when `Extract` finds nothing to read, and nothing is trusted
    /// before its lengths are read. (A manager cannot be built from no archive
    /// at all — `load_mem_buffer` refuses an empty buffer — so the component is
    /// blanked out of the real one.)
    #[test]
    fn an_empty_lstm_component_fails_to_load() {
        let Some(mut mgr) = eng_manager() else { return };
        mgr.overwrite_entry(TessdataType::Lstm, Vec::new());
        assert!(
            LstmRecognizer::load(&mgr).is_err(),
            "an empty component is not an LSTM stack"
        );
    }

    /// Junk where the network belongs is an error too, and not a panic.
    #[test]
    fn garbage_lstm_bytes_fail_to_load() {
        let Some(mut mgr) = eng_manager() else { return };
        mgr.overwrite_entry(TessdataType::Lstm, vec![0xAB; 64]);
        assert!(
            LstmRecognizer::load(&mgr).is_err(),
            "sixty-four bytes of junk are not an LSTM stack"
        );
    }

    /// The flags eng ships say its output runs through the recoder, and its
    /// output loss is not softmax — `SimpleTextOutput` is false for it, which is
    /// the branch the port takes from the network's own output shape.
    #[test]
    fn the_eng_recognizer_recodes_and_is_no_softmax_output() {
        let Some(mgr) = eng_manager() else { return };
        let rec = LstmRecognizer::load(&mgr).expect("load eng recognizer");
        assert_ne!(
            rec.training_flags & TF_COMPRESS_UNICHARSET,
            0,
            "flags {:#x} say the unicharset is compressed",
            rec.training_flags
        );
        assert!(rec.is_recoding());
        assert!(
            !rec.simple_text_output(),
            "eng is no softmax-output network, so its text output is not simple"
        );
    }

    /// The dictionary comes in on the side and can be taken away, which is what
    /// `SetDict(nullptr)` does to leave the recognizer to top-choice output.
    #[test]
    fn the_dictionary_can_be_taken_away() {
        let Some(mgr) = eng_manager() else { return };
        let mut rec = LstmRecognizer::load(&mgr).expect("load eng recognizer");
        assert!(rec.dict().is_some(), "eng ships its dawgs");
        rec.set_dict(None);
        assert!(rec.dict().is_none(), "and they can be dropped");
    }

    /// Nothing decodes to nothing: neither an empty label list nor a run of the
    /// null character gives text.
    #[test]
    fn null_labels_decode_to_nothing() {
        let Some(mgr) = eng_manager() else { return };
        let rec = LstmRecognizer::load(&mgr).expect("load eng recognizer");
        assert_eq!(rec.decode_labels(&[]), "");
        let nulls = vec![rec.null_char; 4];
        assert_eq!(rec.decode_labels(&nulls), "");
    }
}
