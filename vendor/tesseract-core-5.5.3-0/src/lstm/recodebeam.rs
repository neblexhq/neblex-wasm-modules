// Port of src/lstm/recodebeam.{h,cpp} — the CTC-style beam search over the
// recoded code lattice. For every timestep it extends all live beams with
// the legal recoder continuations (final codes emit unichars, next codes
// extend prefixes, duplicates merge the null_char probability), scores them
// with dictionary-aware certainties, and keeps kBeamWidths-sized min-heaps.
//
// Arena design vs C++: RecodeNode* pointers become indices into
// `nodes`/`dawgs` arenas that live for the whole Decode. C++ steals `dawgs`
// through copy-assignment to avoid double-frees; an arena has no frees, so
// sharing an index is behaviorally identical. UpdateHeapIfMatched mutates
// the arena slot in place — a step's nodes are only ever referenced as
// `prev` by nodes created in LATER steps, and C++ does the same mutation.
//
// Arithmetic mirrors the C++ promotions: certainty/rating accumulate as
// f64 (C++ `double`) then narrow to f32 on storage; `float + double`
// certainties narrow per C++ conversion rules.
//
// Secondary beams / extractSymbolChoices (lstm_choice_mode > 0, the ALTO
// choice output) are NOT ported here — they belong to the renderer slice.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use std::collections::HashSet;

use crate::ccutil::genericheap::{GenericHeap, HeapPair};
use crate::ccutil::unicharcompress::{RecodedCharId, UnicharCompress};
use crate::ccutil::unicharset::Unicharset;
use crate::dict::DawgPositionVector;
use crate::dict::runtime::{Dict, NO_PERM, TOP_CHOICE_PERM};
use crate::lstm::networkio::{K_MIN_CERTAINTY, NetworkIO};

// ---- constants (recodebeam.cpp / .h) --------------------------------------

pub const NC_ANYTHING: i32 = 0;
pub const NC_ONLY_DUP: i32 = 1;
pub const NC_NO_DUP: i32 = 2;
pub const NC_COUNT: i32 = 3;

pub const TN_TOP2: i32 = 0;
pub const TN_TOPN: i32 = 1;
pub const TN_ALSO_RAN: i32 = 2;
const TN_COUNT: i32 = 3;

const INVALID_UNICHAR_ID: i32 = -1;
/// C++ UNICHAR_SPACE (SpecialUnicharCodes): ids 0,1,2 = space/Joined/Broken.
const UNICHAR_SPACE: i32 = 0;

const K_BEAM_WIDTHS: [i32; 10] = [5, 10, 16, 16, 16, 16, 16, 16, 16, 16];
const K_NUM_LENGTHS: i32 = 10; // RecodedCharID::kMaxCodeLen + 1
const K_NUM_BEAMS: i32 = 2 * NC_COUNT * K_NUM_LENGTHS; // 60

#[inline]
fn beam_index(is_dawg: bool, cont: i32, length: i32) -> usize {
    ((is_dawg as i32 * NC_COUNT + cont) * K_NUM_LENGTHS + length) as usize
}
#[inline]
fn length_from_beams_index(index: usize) -> i32 {
    index as i32 % K_NUM_LENGTHS
}
#[inline]
fn continuation_from_beams_index(index: usize) -> i32 {
    (index as i32 / K_NUM_LENGTHS) % NC_COUNT
}
#[inline]
fn is_dawg_from_beams_index(index: usize) -> bool {
    index as i32 / (K_NUM_LENGTHS * NC_COUNT) > 0
}

// ---- lattice arena ---------------------------------------------------------

/// One lattice node; `prev`/`dawgs` are arena indices (C++ pointers).
#[derive(Clone, Debug)]
pub struct RecodeNode {
    pub code: i32,
    pub unichar_id: i32,
    pub permuter: i32,
    pub start_of_dawg: bool,
    pub start_of_word: bool,
    pub end_of_word: bool,
    pub duplicate: bool,
    pub certainty: f32,
    pub score: f32,
    pub prev: Option<usize>,
    pub dawgs: Option<usize>,
    pub code_hash: u64,
}

impl Default for RecodeNode {
    /// Mirrors the C++ default ctor (code -1, unichar INVALID, TOP_CHOICE).
    fn default() -> Self {
        RecodeNode {
            code: -1,
            unichar_id: INVALID_UNICHAR_ID,
            permuter: TOP_CHOICE_PERM,
            start_of_dawg: false,
            start_of_word: false,
            end_of_word: false,
            duplicate: false,
            certainty: 0.0,
            score: 0.0,
            prev: None,
            dawgs: None,
            code_hash: 0,
        }
    }
}

/// KDPairInc<float, RecodeNode> by reference: ordered by key (min-heap).
#[derive(Clone, Copy, Debug)]
pub struct RecodePair {
    pub key: f32,
    pub node: usize,
}
impl HeapPair for RecodePair {
    #[inline]
    fn heap_less(&self, other: &Self) -> bool {
        self.key < other.key
    }
}

/// KDPairInc<float, int> for the top-n heap.
#[derive(Clone, Copy, Debug)]
struct IntPair(f32, i32);
impl HeapPair for IntPair {
    #[inline]
    fn heap_less(&self, other: &Self) -> bool {
        self.0 < other.0
    }
}

/// One timestep's beams (RecodeBeam).
struct RecodeBeam {
    beams: Vec<GenericHeap<RecodePair>>,
    /// node arena index per NC_* (C++ RecodeNode best_initial_dawgs_, whose
    /// code < 0 when unset).
    best_initial_dawgs: [Option<usize>; NC_COUNT as usize],
}

impl Default for RecodeBeam {
    fn default() -> Self {
        RecodeBeam {
            beams: (0..K_NUM_BEAMS).map(|_| GenericHeap::default()).collect(),
            best_initial_dawgs: [None; NC_COUNT as usize],
        }
    }
}

impl RecodeBeam {
    fn clear(&mut self) {
        for beam in self.beams.iter_mut() {
            beam.clear();
        }
        for slot in self.best_initial_dawgs.iter_mut() {
            *slot = None;
        }
    }
}

/// Lightweight extraction result for PSM 7/8/10 (full WERD_RES/BLOB
/// machinery arrives with M2; the segmentation logic below is identical to
/// ExtractBestPathAsWords).
#[derive(Clone, Debug)]
pub struct ExtractedWord {
    pub unichar_ids: Vec<i32>,
    pub certs: Vec<f32>,
    pub ratings: Vec<f32>,
    pub permuter: i32,
    pub leading_space: bool,
    pub space_certainty: f32,
    /// timestep indices of the word extent (xcoords mapping for boxes):
    /// the word's ink covers [t_start, t_end) in timesteps, which the caller
    /// scales into page pixels the way `InitializeWord` does
    /// (recodebeam.cpp:634).
    pub t_start: usize,
    pub t_end: usize,
    /// Per-character timestep starts plus the word's end, i.e.
    /// `character_boundaries_[word_start..=word_end]` — the boundaries the
    /// C++ scales into one fake slab per character
    /// (recodebeam.cpp:642-654).
    pub char_ts: Vec<usize>,
    /// Index of the word's first unichar in the line-wide extraction.
    pub unichar_start: usize,
    /// `lstm_choice_mode=2`: CTC alternatives per character.
    pub ctc_choices: Vec<Vec<(String, f32)>>,
    /// `lstm_choice_mode=1`: lattice timestep choices per character.
    pub segmented_timesteps: Vec<Vec<Vec<(String, f32)>>>,
    /// The same choices flattened to the word's timestep order.
    pub timesteps: Vec<Vec<(String, f32)>>,
}

// ---- the beam search --------------------------------------------------------

pub struct RecodeBeamSearch<'a> {
    recoder: &'a UnicharCompress,
    dict: Option<&'a Dict>,
    /// C++ dict_->getUnicharset(): used by the dictionary transitions.
    unicharset: &'a Unicharset,
    space_delimited: bool,
    is_simple_text: bool,
    null_char: i32,
    // arenas
    nodes: Vec<RecodeNode>,
    dawgs: Vec<DawgPositionVector>,
    // per-timestep beams, grown once then reused across Decodes (C++ beam_)
    beams: Vec<RecodeBeam>,
    beam_size: usize,
    // top-n flags for the current timestep
    top_n_flags: Vec<i32>,
    top_code: i32,
    second_code: i32,
    /// Line-wide character boundaries (recodebeam.cpp:349).
    character_boundaries: Vec<usize>,
    /// `SaveMostCertainChoices` per timestep (mode 1).
    timesteps: Vec<Vec<(String, f32)>>,
    /// Per-character timestep choices (mode 1).
    segmented_timesteps: Vec<Vec<Vec<(String, f32)>>>,
    /// `CTC_symbol_choices` per character (mode 2).
    ctc_choices: Vec<Vec<(String, f32)>>,
    /// Codes the secondary decode must exclude per character.
    excluded_unichars: Vec<HashSet<i32>>,
}

impl<'a> RecodeBeamSearch<'a> {
    pub fn new(
        recoder: &'a UnicharCompress,
        null_char: i32,
        simple_text: bool,
        dict: Option<&'a Dict>,
        unicharset: &'a Unicharset,
    ) -> Self {
        let mut space_delimited = true;
        if let Some(d) = dict {
            if !d.is_space_delimited_lang(unicharset) {
                space_delimited = false;
            }
        }
        RecodeBeamSearch {
            recoder,
            dict,
            unicharset,
            space_delimited,
            is_simple_text: simple_text,
            null_char,
            nodes: Vec::new(),
            dawgs: Vec::new(),
            beams: Vec::new(),
            beam_size: 0,
            top_n_flags: Vec::new(),
            top_code: -1,
            second_code: -1,
            character_boundaries: Vec::new(),
            timesteps: Vec::new(),
            segmented_timesteps: Vec::new(),
            ctc_choices: Vec::new(),
            excluded_unichars: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        self.nodes.clear();
        self.dawgs.clear();
        self.beams.clear();
        self.beam_size = 0;
        self.timesteps.clear();
        self.segmented_timesteps.clear();
        self.ctc_choices.clear();
        self.excluded_unichars.clear();
        self.character_boundaries.clear();
    }

    fn alloc_node(&mut self, node: RecodeNode) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn alloc_dawgs(&mut self, v: DawgPositionVector) -> usize {
        self.dawgs.push(v);
        self.dawgs.len() - 1
    }

    /// `ComputeCodeHash`.
    fn compute_code_hash(&self, code: i32, dup: bool, prev: Option<usize>) -> u64 {
        let mut hash = match prev {
            Some(p) => self.nodes[p].code_hash,
            None => 0,
        };
        if !dup && code != self.null_char {
            let num_classes = self.recoder.code_range() as u64;
            let carry = ((hash >> 32) * num_classes) >> 32;
            hash = hash.wrapping_mul(num_classes);
            hash = hash.wrapping_add(carry);
            hash = hash.wrapping_add(code as u64);
        }
        hash
    }

    // ---- main decode -------------------------------------------------------

    /// `Decode(output, dict_ratio, cert_offset, worst_dict_cert, charset)`.
    /// `charset` is the whitelist/blacklist-filtered set (C++ nullptr in
    /// the labels path = no filtering).
    pub fn decode(
        &mut self,
        output: &NetworkIO,
        dict_ratio: f64,
        cert_offset: f64,
        worst_dict_cert: f64,
        charset: Option<&Unicharset>,
        choice_mode: i32,
    ) {
        self.reset();
        for t in 0..output.width() as usize {
            self.compute_top_n(output.f_row(t), K_BEAM_WIDTHS[0]);
            self.decode_step(
                output.f_row(t),
                t,
                dict_ratio,
                cert_offset,
                worst_dict_cert,
                charset,
            );
            if choice_mode > 0 {
                if let Some(cs) = charset {
                    self.save_most_certain_choices(output.f_row(t), cs);
                }
            }
        }
    }

    /// `ComputeTopN` — fills top_n_flags_ for the current timestep.
    fn compute_top_n(&mut self, outputs: &[f32], top_n: i32) {
        self.top_n_flags.clear();
        self.top_n_flags.resize(outputs.len(), TN_ALSO_RAN);
        self.top_code = -1;
        self.second_code = -1;
        let mut heap: GenericHeap<IntPair> = GenericHeap::default();
        for (i, &v) in outputs.iter().enumerate() {
            if heap.size() < top_n as usize || v > heap.peek_top().0 {
                heap.push(&IntPair(v, i as i32));
                if heap.size() > top_n as usize {
                    heap.pop();
                }
            }
        }
        while !heap.is_empty() {
            let entry = heap.pop().unwrap();
            if heap.size() > 1 {
                self.top_n_flags[entry.1 as usize] = TN_TOPN;
            } else {
                self.top_n_flags[entry.1 as usize] = TN_TOP2;
                if heap.is_empty() {
                    self.top_code = entry.1;
                } else {
                    self.second_code = entry.1;
                }
            }
        }
        self.top_n_flags[self.null_char as usize] = TN_TOP2;
    }

    /// `DecodeStep`.
    fn decode_step(
        &mut self,
        outputs: &[f32],
        t: usize,
        dict_ratio: f64,
        cert_offset: f64,
        worst_dict_cert: f64,
        charset: Option<&Unicharset>,
    ) {
        if self.beams.len() == t {
            self.beams.push(RecodeBeam::default());
        }
        self.beam_size = t + 1;
        self.beams[t].clear();
        if t == 0 {
            // The first step can only use singles and initials.
            let idx = beam_index(false, NC_ANYTHING, 0);
            self.continue_context(
                None,
                idx,
                outputs,
                TN_TOP2,
                charset,
                dict_ratio,
                cert_offset,
                worst_dict_cert,
                t,
            );
            if self.dict.is_some() {
                let idx = beam_index(true, NC_ANYTHING, 0);
                self.continue_context(
                    None,
                    idx,
                    outputs,
                    TN_TOP2,
                    charset,
                    dict_ratio,
                    cert_offset,
                    worst_dict_cert,
                    t,
                );
            }
        } else {
            let mut total_beam = 0i32;
            // Walk scores by group (top2, topn, rest) while the beam is
            // empty, so an empty intersection with valid codes still decodes.
            for tn in 0..TN_COUNT {
                let top_n = tn;
                for index in 0..K_NUM_BEAMS as usize {
                    // Backwards: doesn't guarantee best-first but comes
                    // before most of the worst (cheaper early termination).
                    let n = self.beams[t - 1].beams[index].size();
                    let mut node_idxs: Vec<usize> = Vec::with_capacity(n);
                    for i in (0..n).rev() {
                        node_idxs.push(self.beams[t - 1].beams[index].get(i).node);
                    }
                    for node in node_idxs {
                        self.continue_context(
                            Some(node),
                            index,
                            outputs,
                            top_n,
                            charset,
                            dict_ratio,
                            cert_offset,
                            worst_dict_cert,
                            t,
                        );
                    }
                }
                for index in 0..K_NUM_BEAMS as usize {
                    if continuation_from_beams_index(index) == NC_ANYTHING {
                        total_beam += self.beams[t].beams[index].size() as i32;
                    }
                }
                if total_beam > 0 {
                    break;
                }
            }
            // The single best initial dawg per continuation state is pushed
            // once, so it doesn't blow up the beam.
            for c in 0..NC_COUNT as usize {
                if let Some(bid) = self.beams[t].best_initial_dawgs[c] {
                    if self.nodes[bid].code >= 0 {
                        let index = beam_index(true, c as i32, 0);
                        self.push_heap_if_better_node(K_BEAM_WIDTHS[0], bid, t, index);
                    }
                }
            }
        }
    }

    /// `ContinueContext` — all legal continuations of one beam slot.
    #[allow(clippy::too_many_arguments)]
    fn continue_context(
        &mut self,
        prev: Option<usize>,
        index: usize,
        outputs: &[f32],
        top_n_flag: i32,
        charset: Option<&Unicharset>,
        dict_ratio: f64,
        cert_offset: f64,
        worst_dict_cert: f64,
        step: usize,
    ) {
        let mut prefix = RecodedCharId::default();
        let mut full_code = RecodedCharId::default();
        let mut previous = prev;
        let length = length_from_beams_index(index);
        let use_dawgs = is_dawg_from_beams_index(index);
        let prev_cont = continuation_from_beams_index(index);
        // Walk the node chain back `length` codes, skipping dups/nulls.
        let mut p = length - 1;
        while p >= 0 {
            let Some(mut pi) = previous else { break };
            loop {
                let nd = &self.nodes[pi];
                if !(nd.duplicate || nd.code == self.null_char) {
                    break;
                }
                match nd.prev {
                    Some(np) => pi = np,
                    None => {
                        pi = usize::MAX; // signal exhausted
                        break;
                    }
                }
            }
            if pi == usize::MAX {
                break;
            }
            let c = self.nodes[pi].code;
            prefix.set(p as usize, c);
            full_code.set(p as usize, c);
            previous = self.nodes[pi].prev;
            p -= 1;
        }

        // duplicate / null-merge continuations of the previous node itself
        if let Some(pi) = prev {
            if !self.is_simple_text {
                let prev_code = self.nodes[pi].code;
                if self.top_n_flags[prev_code as usize] == top_n_flag {
                    let prev_uni = self.nodes[pi].unichar_id;
                    if prev_cont != NC_NO_DUP {
                        let cert = (NetworkIO::prob_to_certainty(outputs[prev_code as usize])
                            as f64
                            + cert_offset) as f32;
                        self.push_dup_or_no_dawg_if_better(
                            length,
                            true,
                            prev_code,
                            prev_uni,
                            cert,
                            worst_dict_cert,
                            dict_ratio,
                            use_dawgs,
                            NC_ANYTHING,
                            Some(pi),
                            step,
                        );
                    }
                    if prev_cont == NC_ANYTHING
                        && top_n_flag == TN_TOP2
                        && prev_code != self.null_char
                    {
                        let prob = outputs[prev_code as usize] + outputs[self.null_char as usize];
                        let cert = (NetworkIO::prob_to_certainty(prob) as f64 + cert_offset) as f32;
                        self.push_dup_or_no_dawg_if_better(
                            length,
                            true,
                            prev_code,
                            prev_uni,
                            cert,
                            worst_dict_cert,
                            dict_ratio,
                            use_dawgs,
                            NC_NO_DUP,
                            Some(pi),
                            step,
                        );
                    }
                }
                if prev_cont == NC_ONLY_DUP {
                    return;
                }
                if prev_code != self.null_char
                    && length > 0
                    && self.top_n_flags[self.null_char as usize] == top_n_flag
                {
                    // nulls are allowed INSIDE multi-code sequences (they are
                    // implicit between the code letters)
                    let cert = (NetworkIO::prob_to_certainty(outputs[self.null_char as usize])
                        as f64
                        + cert_offset) as f32;
                    self.push_dup_or_no_dawg_if_better(
                        length,
                        false,
                        self.null_char,
                        INVALID_UNICHAR_ID,
                        cert,
                        worst_dict_cert,
                        dict_ratio,
                        use_dawgs,
                        NC_ANYTHING,
                        Some(pi),
                        step,
                    );
                }
            }
        }

        // final-code continuations emit a unichar
        if let Some(final_codes) = self.recoder.get_final_codes(&prefix) {
            let codes: Vec<i32> = final_codes.clone();
            for code in codes {
                if self.top_n_flags[code as usize] != top_n_flag {
                    continue;
                }
                if let Some(pi) = prev {
                    if !self.is_simple_text && self.nodes[pi].code == code {
                        continue;
                    }
                }
                let mut cert = (NetworkIO::prob_to_certainty(outputs[code as usize]) as f64
                    + cert_offset) as f32;
                if cert < K_MIN_CERTAINTY && code != self.null_char {
                    continue;
                }
                let mut fc = full_code.clone();
                fc.set(length as usize, code);
                let mut unichar_id = self.recoder.decode_unichar(&fc);
                if length == 0 && code == self.null_char {
                    unichar_id = INVALID_UNICHAR_ID;
                }
                if unichar_id != INVALID_UNICHAR_ID
                    && charset.is_some_and(|cs| !cs.get_enabled(unichar_id))
                {
                    continue; // disabled by whitelist/blacklist
                }
                self.continue_unichar(
                    code,
                    unichar_id,
                    cert,
                    worst_dict_cert,
                    dict_ratio,
                    use_dawgs,
                    NC_ANYTHING,
                    prev,
                    step,
                );
                if top_n_flag == TN_TOP2 && code != self.null_char {
                    let mut prob = outputs[code as usize] + outputs[self.null_char as usize];
                    if let Some(pi) = prev {
                        let pn = &self.nodes[pi];
                        if prev_cont == NC_ANYTHING
                            && pn.code != self.null_char
                            && ((pn.code == self.top_code && code == self.second_code)
                                || (code == self.top_code && pn.code == self.second_code))
                        {
                            prob += outputs[pn.code as usize];
                        }
                    }
                    cert = (NetworkIO::prob_to_certainty(prob) as f64 + cert_offset) as f32;
                    self.continue_unichar(
                        code,
                        unichar_id,
                        cert,
                        worst_dict_cert,
                        dict_ratio,
                        use_dawgs,
                        NC_ONLY_DUP,
                        prev,
                        step,
                    );
                }
            }
        }

        // partial-code continuations
        if let Some(next_codes) = self.recoder.get_next_codes(&prefix) {
            let codes: Vec<i32> = next_codes.clone();
            for code in codes {
                if self.top_n_flags[code as usize] != top_n_flag {
                    continue;
                }
                if let Some(pi) = prev {
                    if !self.is_simple_text && self.nodes[pi].code == code {
                        continue;
                    }
                }
                let mut cert = (NetworkIO::prob_to_certainty(outputs[code as usize]) as f64
                    + cert_offset) as f32;
                self.push_dup_or_no_dawg_if_better(
                    length + 1,
                    false,
                    code,
                    INVALID_UNICHAR_ID,
                    cert,
                    worst_dict_cert,
                    dict_ratio,
                    use_dawgs,
                    NC_ANYTHING,
                    prev,
                    step,
                );
                if top_n_flag == TN_TOP2 && code != self.null_char {
                    let mut prob = outputs[code as usize] + outputs[self.null_char as usize];
                    if let Some(pi) = prev {
                        let pn = &self.nodes[pi];
                        if prev_cont == NC_ANYTHING
                            && pn.code != self.null_char
                            && ((pn.code == self.top_code && code == self.second_code)
                                || (code == self.top_code && pn.code == self.second_code))
                        {
                            prob += outputs[pn.code as usize];
                        }
                    }
                    cert = (NetworkIO::prob_to_certainty(prob) as f64 + cert_offset) as f32;
                    self.push_dup_or_no_dawg_if_better(
                        length + 1,
                        false,
                        code,
                        INVALID_UNICHAR_ID,
                        cert,
                        worst_dict_cert,
                        dict_ratio,
                        use_dawgs,
                        NC_ONLY_DUP,
                        prev,
                        step,
                    );
                }
            }
        }
    }

    /// `ContinueUnichar`.
    #[allow(clippy::too_many_arguments)]
    fn continue_unichar(
        &mut self,
        code: i32,
        unichar_id: i32,
        cert: f32,
        worst_dict_cert: f64,
        dict_ratio: f64,
        use_dawgs: bool,
        cont: i32,
        prev: Option<usize>,
        step: usize,
    ) {
        if use_dawgs {
            if (cert as f64) > worst_dict_cert {
                self.continue_dawg(code, unichar_id, cert, cont, prev, step);
            }
        } else {
            let index = beam_index(false, cont, 0);
            let nodawg_cert = (cert as f64 * dict_ratio) as f32;
            self.push_heap_if_better(
                K_BEAM_WIDTHS[0],
                code,
                unichar_id,
                TOP_CHOICE_PERM,
                false,
                false,
                false,
                false,
                nodawg_cert,
                prev,
                None,
                step,
                index,
            );
            if self.dict.is_some()
                && ((unichar_id == UNICHAR_SPACE && (cert as f64) > worst_dict_cert)
                    || !self.unicharset.is_space_delimited(unichar_id))
            {
                // Any top-choice position that can start a new word (a space
                // or a non-space-delimited char) must also be seeded into the
                // dawg beam.
                let mut dawg_cert = cert;
                let mut permuter = TOP_CHOICE_PERM;
                if unichar_id == UNICHAR_SPACE {
                    permuter = NO_PERM; // see long C++ comment re weak spaces
                } else {
                    dawg_cert = (cert as f64 * dict_ratio) as f32;
                }
                self.push_initial_dawg_if_better(
                    code, unichar_id, permuter, false, false, dawg_cert, cont, prev, step,
                );
            }
        }
    }

    /// `ContinueDawg`.
    fn continue_dawg(
        &mut self,
        code: i32,
        unichar_id: i32,
        cert: f32,
        cont: i32,
        prev: Option<usize>,
        step: usize,
    ) {
        let Some(dict) = self.dict else { return };
        let dawg_index = beam_index(true, cont, 0);
        let nodawg_index = beam_index(false, cont, 0);
        if unichar_id == INVALID_UNICHAR_ID {
            self.push_heap_if_better(
                K_BEAM_WIDTHS[0],
                code,
                unichar_id,
                NO_PERM,
                false,
                false,
                false,
                false,
                cert,
                prev,
                None,
                step,
                dawg_index,
            );
            return;
        }
        // Avoid the dictionary probe if this score can't beat either heap.
        let mut score = cert;
        if let Some(p) = prev {
            score += self.nodes[p].score;
        }
        {
            let dawg_heap = &self.beams[step].beams[dawg_index];
            let nodawg_heap = &self.beams[step].beams[nodawg_index];
            let dawg_full_top = dawg_heap.size() >= K_BEAM_WIDTHS[0] as usize
                && score <= self.nodes[dawg_heap.peek_top().node].score;
            let nodawg_full_top = nodawg_heap.size() >= K_BEAM_WIDTHS[0] as usize
                && score <= self.nodes[nodawg_heap.peek_top().node].score;
            if dawg_full_top && nodawg_full_top {
                return;
            }
        }
        // Prev may be a partial code, null_char, or duplicate, so scan back
        // to the last node with a valid unichar_id.
        let mut uni_prev = prev;
        while let Some(i) = uni_prev {
            let nd = &self.nodes[i];
            if nd.unichar_id != INVALID_UNICHAR_ID && !nd.duplicate {
                break;
            }
            uni_prev = nd.prev;
        }
        if unichar_id == UNICHAR_SPACE {
            if let Some(u) = uni_prev {
                if self.nodes[u].end_of_word {
                    let perm = self.nodes[u].permuter;
                    self.push_initial_dawg_if_better(
                        code, unichar_id, perm, false, false, cert, cont, prev, step,
                    );
                    self.push_heap_if_better(
                        K_BEAM_WIDTHS[0],
                        code,
                        unichar_id,
                        perm,
                        false,
                        false,
                        false,
                        false,
                        cert,
                        prev,
                        None,
                        step,
                        nodawg_index,
                    );
                }
            }
            return;
        }
        if let Some(u) = uni_prev {
            let nd = &self.nodes[u];
            if nd.start_of_dawg
                && nd.unichar_id != UNICHAR_SPACE
                && self.unicharset.is_space_delimited(nd.unichar_id)
                && self.unicharset.is_space_delimited(unichar_id)
            {
                return; // can't break words between space-delimited chars
            }
        }
        let active: DawgPositionVector;
        let word_start: bool;
        match uni_prev {
            None => {
                active = dict.default_dawgs(); // starting from line beginning
                word_start = true;
            }
            Some(u) => {
                match self.nodes[u].dawgs {
                    Some(di) => {
                        active = self.dawgs[di].clone();
                    }
                    None => return, // can't continue a non-dict word
                }
                word_start = self.nodes[u].start_of_dawg;
            }
        }
        // C++ passes dawg_args with permuter initialized NO_PERM, so the
        // result is always curr_perm here (the COMPOUND keep-rule matters
        // only for the legacy engine's word-choice callers).
        let mut updated = DawgPositionVector::default();
        let us = self.unicharset;
        let (permuter, valid_end) =
            dict.def_letter_is_okay(&active, us, unichar_id, false, NO_PERM, &mut updated);
        if permuter != NO_PERM {
            let di = self.alloc_dawgs(updated.clone());
            self.push_heap_if_better(
                K_BEAM_WIDTHS[0],
                code,
                unichar_id,
                permuter,
                false,
                word_start,
                valid_end,
                false,
                cert,
                prev,
                Some(di),
                step,
                dawg_index,
            );
            if valid_end && !self.space_delimited {
                // Non-space-delimited languages can start a new word right
                // after a valid end — seed the initial dawg state as well.
                self.push_initial_dawg_if_better(
                    code, unichar_id, permuter, word_start, true, cert, cont, prev, step,
                );
                self.push_heap_if_better(
                    K_BEAM_WIDTHS[0],
                    code,
                    unichar_id,
                    permuter,
                    false,
                    word_start,
                    true,
                    false,
                    cert,
                    prev,
                    None,
                    step,
                    nodawg_index,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn push_dup_or_no_dawg_if_better(
        &mut self,
        length: i32,
        dup: bool,
        code: i32,
        unichar_id: i32,
        cert: f32,
        worst_dict_cert: f64,
        dict_ratio: f64,
        use_dawgs: bool,
        cont: i32,
        prev: Option<usize>,
        step: usize,
    ) {
        let index = beam_index(use_dawgs, cont, length);
        let width = K_BEAM_WIDTHS[length as usize];
        if use_dawgs {
            if (cert as f64) > worst_dict_cert {
                let permuter = prev.map(|p| self.nodes[p].permuter).unwrap_or(NO_PERM);
                self.push_heap_if_better(
                    width, code, unichar_id, permuter, false, false, false, dup, cert, prev, None,
                    step, index,
                );
            }
        } else {
            let cert = (cert as f64 * dict_ratio) as f32;
            if cert >= K_MIN_CERTAINTY || code == self.null_char {
                let permuter = prev
                    .map(|p| self.nodes[p].permuter)
                    .unwrap_or(TOP_CHOICE_PERM);
                self.push_heap_if_better(
                    width, code, unichar_id, permuter, false, false, false, dup, cert, prev, None,
                    step, index,
                );
            }
        }
        let _ = dup;
    }

    /// `PushHeapIfBetter` (field-by-field form). The dup flag is passed
    /// positionally like C++'s `dup` parameter.
    #[allow(clippy::too_many_arguments)]
    fn push_heap_if_better(
        &mut self,
        max_size: i32,
        code: i32,
        unichar_id: i32,
        permuter: i32,
        dawg_start: bool,
        word_start: bool,
        end: bool,
        dup: bool,
        cert: f32,
        prev: Option<usize>,
        d: Option<usize>,
        step: usize,
        index: usize,
    ) {
        let mut score = cert;
        if let Some(p) = prev {
            score += self.nodes[p].score;
        }
        let dominated = {
            let heap = &self.beams[step].beams[index];
            !(heap.size() < max_size as usize || score > self.nodes[heap.peek_top().node].score)
        };
        if dominated {
            return; // d is dropped (C++: delete d)
        }
        let hash = self.compute_code_hash(code, dup, prev);
        let node = RecodeNode {
            code,
            unichar_id,
            permuter,
            start_of_dawg: dawg_start,
            start_of_word: word_start,
            end_of_word: end,
            duplicate: dup,
            certainty: cert,
            score,
            prev,
            dawgs: d,
            code_hash: hash,
        };
        let new_idx = self.alloc_node(node);
        if self.update_heap_if_matched(new_idx, step, index) {
            return;
        }
        let heap = &mut self.beams[step].beams[index];
        heap.push(&RecodePair {
            key: score,
            node: new_idx,
        });
        if heap.size() > max_size as usize {
            heap.pop();
        }
    }

    /// `PushHeapIfBetter(int, RecodeNode*, RecodeHeap*)` — pushes a copy of
    /// an existing node (used for the best initial dawg).
    fn push_heap_if_better_node(
        &mut self,
        max_size: i32,
        node_idx: usize,
        step: usize,
        index: usize,
    ) {
        let score = self.nodes[node_idx].score;
        let dominated = {
            let heap = &self.beams[step].beams[index];
            !(heap.size() < max_size as usize || score > self.nodes[heap.peek_top().node].score)
        };
        if dominated {
            return;
        }
        let mut node = self.nodes[node_idx].clone();
        node.prev = self.nodes[node_idx].prev; // (C++ copies the node verbatim)
        let new_idx = self.alloc_node(node);
        if self.update_heap_if_matched(new_idx, step, index) {
            return;
        }
        let heap = &mut self.beams[step].beams[index];
        heap.push(&RecodePair {
            key: score,
            node: new_idx,
        });
        if heap.size() > max_size as usize {
            heap.pop();
        }
    }

    /// `PushInitialDawgIfBetter` — per-step/per-cont single best seed node.
    #[allow(clippy::too_many_arguments)]
    fn push_initial_dawg_if_better(
        &mut self,
        code: i32,
        unichar_id: i32,
        permuter: i32,
        start: bool,
        end: bool,
        cert: f32,
        cont: i32,
        prev: Option<usize>,
        step: usize,
    ) {
        let Some(dict) = self.dict else { return };
        let mut score = cert;
        if let Some(p) = prev {
            score += self.nodes[p].score;
        }
        let dominated = match self.beams[step].best_initial_dawgs[cont as usize] {
            Some(bid) => score <= self.nodes[bid].score,
            None => false,
        };
        if dominated {
            return;
        }
        let initial = dict.default_dawgs();
        let di = self.alloc_dawgs(initial);
        let hash = self.compute_code_hash(code, false, prev);
        let node = RecodeNode {
            code,
            unichar_id,
            permuter,
            start_of_dawg: true,
            start_of_word: start,
            end_of_word: end,
            duplicate: false,
            certainty: cert,
            score,
            prev,
            dawgs: Some(di),
            code_hash: hash,
        };
        let idx = self.alloc_node(node);
        self.beams[step].best_initial_dawgs[cont as usize] = Some(idx);
    }

    /// `UpdateHeapIfMatched` — linear scan for a node with the same
    /// (code, code_hash, permuter, start_of_dawg); take the better score.
    fn update_heap_if_matched(&mut self, new_idx: usize, step: usize, index: usize) -> bool {
        let (nc, nh, np, ns, nscore) = {
            let n = &self.nodes[new_idx];
            (n.code, n.code_hash, n.permuter, n.start_of_dawg, n.score)
        };
        // scan for a key match
        let matched_slot: Option<usize> = {
            let heap = &self.beams[step].beams[index];
            (0..heap.size()).find(|&slot| {
                let oi = heap.get(slot).node;
                let o = &self.nodes[oi];
                o.code == nc && o.code_hash == nh && o.permuter == np && o.start_of_dawg == ns
            })
        };
        let Some(slot) = matched_slot else {
            return false;
        };
        let oi = self.beams[step].beams[index].get(slot).node;
        let better = {
            let heap = &self.beams[step].beams[index];
            oi != new_idx && nscore > self.nodes[heap.get(slot).node].score
        };
        if better {
            // C++: node = *new_node; i.key() = score; Reshuffle.
            let new_node = self.nodes[new_idx].clone();
            self.nodes[oi] = new_node.clone();
            let heap = &mut self.beams[step].beams[index];
            heap.heap_mut()[slot].key = new_node.score;
            heap.reshuffle(slot);
        }
        true
    }

    // ---- path extraction ---------------------------------------------------

    /// `ExtractPath` — backtrack + reverse.
    fn extract_path(&self, node: Option<usize>) -> Vec<usize> {
        let mut path = Vec::new();
        let mut cur = node;
        while let Some(i) = cur {
            path.push(i);
            cur = self.nodes[i].prev;
        }
        path.reverse();
        path
    }

    /// `ExtractBestPaths` — best (and second best) terminal nodes.
    fn extract_best_paths(&self) -> (Option<usize>, Option<usize>) {
        let mut best_node: Option<usize> = None;
        let mut second_best_node: Option<usize> = None;
        let last = self.beam_size - 1;
        for c in 0..NC_COUNT {
            if c == NC_ONLY_DUP {
                continue;
            }
            for is_dawg in 0..2 {
                let index = beam_index(is_dawg != 0, c, 0);
                let heap = &self.beams[last].beams[index];
                for h in 0..heap.size() {
                    let node = heap.get(h).node;
                    if is_dawg != 0 {
                        // The dawg node may be null_char/duplicate: scan back
                        // to the last valid unichar node and require word end.
                        let mut dawg_node = Some(node);
                        while let Some(d) = dawg_node {
                            let nd = &self.nodes[d];
                            if nd.unichar_id != INVALID_UNICHAR_ID && !nd.duplicate {
                                break;
                            }
                            dawg_node = nd.prev;
                        }
                        match dawg_node {
                            None => continue,
                            Some(d) => {
                                let nd = &self.nodes[d];
                                if !nd.end_of_word && nd.unichar_id != UNICHAR_SPACE {
                                    continue; // dawg node invalid
                                }
                            }
                        }
                    }
                    let s = self.nodes[node].score;
                    if best_node.is_none_or(|b| s > self.nodes[b].score) {
                        second_best_node = best_node;
                        best_node = Some(node);
                    } else if second_best_node.is_none_or(|sb| s > self.nodes[sb].score) {
                        second_best_node = Some(node);
                    }
                }
            }
        }
        (best_node, second_best_node)
    }

    /// `ExtractBestPathAsLabels` — simple CTC labels + xcoords.
    pub fn extract_best_path_as_labels(&self) -> (Vec<i32>, Vec<usize>) {
        let (best, _) = self.extract_best_paths();
        let path = self.extract_path(best);
        let mut labels: Vec<i32> = Vec::new();
        let mut xcoords: Vec<usize> = Vec::new();
        let mut t = 0usize;
        let width = path.len();
        while t < width {
            let label = self.nodes[path[t]].code;
            if label != self.null_char {
                labels.push(label);
                xcoords.push(t);
            }
            t += 1;
            while t < width && !self.is_simple_text && self.nodes[path[t]].code == label {
                t += 1;
            }
        }
        xcoords.push(width);
        (labels, xcoords)
    }

    /// `ExtractPathAsUnicharIds` — CTC dedup with rating/certainty merges.
    /// Returns (ids, certs, ratings, xcoords, char_boundaries).
    #[allow(clippy::type_complexity)]
    pub fn extract_path_as_unichar_ids(
        &self,
        path: &[usize],
    ) -> (Vec<i32>, Vec<f32>, Vec<f32>, Vec<usize>, Vec<usize>) {
        let mut unichar_ids = Vec::new();
        let mut certs: Vec<f32> = Vec::new();
        let mut ratings: Vec<f32> = Vec::new();
        let mut xcoords = Vec::new();
        let mut starts = Vec::new();
        let mut ends = Vec::new();
        let mut t = 0usize;
        let width = path.len();
        while t < width {
            // double accumulators exactly like C++
            let mut certainty = 0.0f64;
            let mut rating = 0.0f64;
            while t < width && self.nodes[path[t]].unichar_id == INVALID_UNICHAR_ID {
                let cert = self.nodes[path[t]].certainty;
                t += 1;
                if (cert as f64) < certainty {
                    certainty = cert as f64;
                }
                rating -= cert as f64;
            }
            starts.push(t);
            if t < width {
                let unichar_id = self.nodes[path[t]].unichar_id;
                if unichar_id == UNICHAR_SPACE
                    && !certs.is_empty()
                    && self.nodes[path[t]].permuter != NO_PERM
                {
                    // rating/certainty of a dict-trailing space go to the
                    // previous character, not the space
                    let last = *certs.last().unwrap();
                    if certainty < last as f64 {
                        *certs.last_mut().unwrap() = certainty as f32;
                    }
                    let r = ratings.last_mut().unwrap();
                    *r = (*r as f64 + rating) as f32;
                    certainty = 0.0;
                    rating = 0.0;
                }
                unichar_ids.push(unichar_id);
                xcoords.push(t);
                loop {
                    let cert = self.nodes[path[t]].certainty;
                    t += 1;
                    if (cert as f64) < certainty
                        || (unichar_id == UNICHAR_SPACE
                            && self.nodes[path[t - 1]].permuter == NO_PERM)
                    {
                        certainty = cert as f64;
                    }
                    rating -= cert as f64;
                    if t >= width || !self.nodes[path[t]].duplicate {
                        break;
                    }
                }
                ends.push(t);
                certs.push(certainty as f32);
                ratings.push(rating as f32);
            } else if !certs.is_empty() {
                let last = *certs.last().unwrap();
                if certainty < last as f64 {
                    *certs.last_mut().unwrap() = certainty as f32;
                }
                let r = ratings.last_mut().unwrap();
                *r = (*r as f64 + rating) as f32;
            }
        }
        starts.push(width);
        // CalculateCharBoundaries
        let mut boundaries = vec![0usize];
        for i in 0..ends.len() {
            let middle = (starts[i + 1] - ends[i]) / 2;
            boundaries.push(ends[i] + middle);
        }
        if boundaries.len() > 1 {
            boundaries.pop();
        }
        boundaries.push(width);
        xcoords.push(width);
        (unichar_ids, certs, ratings, xcoords, boundaries)
    }

    /// `ExtractBestPathAsWords` (lightweight port; see ExtractedWord).
    /// `SaveMostCertainChoices` (recodebeam.cpp:136): the per-timestep
    /// alternatives for mode 1, sorted by probability.
    fn save_most_certain_choices(&mut self, outputs: &[f32], charset: &Unicharset) {
        let mut choices: Vec<(String, f32)> = Vec::new();
        let n = outputs.len();
        for (i, &v) in outputs.iter().enumerate() {
            if v < 0.01 {
                continue;
            }
            let id = if i + 2 >= n {
                None
            } else if i > 0 {
                Some((i + 2) as i32)
            } else {
                Some(i as i32)
            };
            let character = id
                .map(|id| String::from_utf8_lossy(charset.id_to_unichar(id)).into_owned())
                .unwrap_or_default();
            let pos = choices
                .iter()
                .position(|(_, c)| *c < v)
                .unwrap_or(choices.len());
            choices.insert(pos, (character, v));
        }
        self.timesteps.push(choices);
    }

    /// `ComputeSecTopN` (recodebeam.cpp:702): top-n with the excluded codes
    /// removed.
    fn compute_sec_top_n(&mut self, outputs: &[f32], top_n: i32, excluded: &HashSet<i32>) {
        self.top_n_flags.clear();
        self.top_n_flags.resize(outputs.len(), TN_ALSO_RAN);
        self.top_code = -1;
        self.second_code = -1;
        let mut heap: GenericHeap<IntPair> = GenericHeap::default();
        for (i, &v) in outputs.iter().enumerate() {
            if (heap.size() < top_n as usize || v > heap.peek_top().0)
                && !excluded.contains(&(i as i32))
            {
                heap.push(&IntPair(v, i as i32));
                if heap.size() > top_n as usize {
                    heap.pop();
                }
            }
        }
        while !heap.is_empty() {
            let entry = heap.pop().unwrap();
            if heap.size() > 1 {
                self.top_n_flags[entry.1 as usize] = TN_TOPN;
            } else {
                self.top_n_flags[entry.1 as usize] = TN_TOP2;
                if heap.is_empty() {
                    self.top_code = entry.1;
                } else {
                    self.second_code = entry.1;
                }
            }
        }
        self.top_n_flags[self.null_char as usize] = TN_TOP2;
    }

    /// `DecodeSecondaryBeams` (recodebeam.cpp:113): the next-best decode with
    /// `excluded` codes removed per character bucket.
    #[allow(clippy::too_many_arguments)]
    fn decode_secondary(
        &mut self,
        output: &NetworkIO,
        dict_ratio: f64,
        cert_offset: f64,
        worst_dict_cert: f64,
        charset: Option<&Unicharset>,
        boundaries: &[usize],
        excluded: &[HashSet<i32>],
    ) {
        self.reset();
        self.character_boundaries = boundaries.to_vec();
        let mut bucket = 0usize;
        for t in 0..output.width() as usize {
            while bucket + 1 < boundaries.len() && t >= boundaries[bucket + 1] {
                bucket += 1;
            }
            let ex = excluded.get(bucket).cloned().unwrap_or_default();
            self.compute_sec_top_n(output.f_row(t), K_BEAM_WIDTHS[0], &ex);
            self.decode_step(
                output.f_row(t),
                t,
                dict_ratio,
                cert_offset,
                worst_dict_cert,
                charset,
            );
        }
    }

    /// `extractSymbolChoices` (recodebeam.cpp:407): one best unichar and its
    /// rating for each character, plus the codes the next pass must exclude.
    fn extract_symbol_choices(&mut self, charset: &Unicharset) {
        self.ctc_choices.clear();
        self.excluded_unichars.clear();
        if self.character_boundaries.len() < 2 {
            return;
        }
        let boundaries = self.character_boundaries.clone();
        for j in 1..boundaries.len() {
            let backpath = boundaries[j].saturating_sub(boundaries[j - 1]);
            let mut best_node: Option<usize> = None;
            let mut best_score = f32::NEG_INFINITY;
            if boundaries[j] > 0 && boundaries[j] - 1 < self.beams.len() {
                // C++ `beams_->heap()` is the first beam's heap only.
                let heap = &self.beams[boundaries[j] - 1].beams[0];
                {
                    for h in 0..heap.size() {
                        let node = heap.get(h).node;
                        let mut cur = Some(node);
                        let mut steps = 0usize;
                        let mut valid = false;
                        while let Some(n) = cur {
                            if steps >= backpath {
                                break;
                            }
                            let nd = &self.nodes[n];
                            if nd.code != self.null_char && nd.unichar_id != INVALID_UNICHAR_ID {
                                valid = true;
                                break;
                            }
                            cur = nd.prev;
                            steps += 1;
                        }
                        if valid && self.nodes[node].score > best_score {
                            best_score = self.nodes[node].score;
                            best_node = Some(node);
                        }
                    }
                }
            }
            let mut choices = Vec::new();
            let mut exclusions = HashSet::new();
            if let Some(best) = best_node {
                let path = self.extract_path(Some(best));
                let start = path.len().saturating_sub(backpath);
                let best_nodes = &path[start..];
                let (ids, _certs, ratings, _xcoords, _bounds) =
                    self.extract_path_as_unichar_ids(best_nodes);
                if !ids.is_empty() {
                    let mut best_pos = 0usize;
                    for i in 1..ratings.len() {
                        if ratings[i] < ratings[best_pos] {
                            best_pos = i;
                        }
                    }
                    let id = ids[best_pos];
                    let text = String::from_utf8_lossy(charset.id_to_unichar(id)).into_owned();
                    choices.push((text, ratings[best_pos]));
                    for &n in best_nodes {
                        if self.nodes[n].code != self.null_char {
                            exclusions.insert(self.nodes[n].code);
                        }
                    }
                }
            }
            self.ctc_choices.push(choices);
            self.excluded_unichars.push(exclusions);
        }
    }

    /// `segmentTimestepsByCharacters` + `combineSegmentedTimesteps`
    /// (recodebeam.cpp:163): split the saved timesteps at the character
    /// boundaries and flatten them per word.
    fn segment_timesteps_by_characters(&mut self) {
        self.segmented_timesteps.clear();
        for i in 1..self.character_boundaries.len() {
            let mut segment = Vec::new();
            for j in self.character_boundaries[i - 1]..self.character_boundaries[i] {
                if let Some(ts) = self.timesteps.get(j) {
                    segment.push(ts.clone());
                }
            }
            self.segmented_timesteps.push(segment);
        }
    }

    /// Finish mode-1/2 choices after the best path is extracted: build the
    /// line-wide boundaries, run the primary extraction and the secondary
    /// passes, and attach per-word choices.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_choices(
        &mut self,
        words: &mut [ExtractedWord],
        output: &NetworkIO,
        dict_ratio: f64,
        cert_offset: f64,
        worst_dict_cert: f64,
        charset: &Unicharset,
        choice_mode: i32,
        iterations: i32,
    ) {
        if choice_mode <= 0 {
            return;
        }
        let mut boundaries: Vec<usize> = Vec::new();
        for word in words.iter() {
            for &b in &word.char_ts {
                if boundaries.last() != Some(&b) {
                    boundaries.push(b);
                }
            }
        }
        self.character_boundaries = boundaries.clone();
        self.extract_symbol_choices(charset);
        for _ in 0..iterations {
            let mut secondary = RecodeBeamSearch::new(
                self.recoder,
                self.null_char,
                self.is_simple_text,
                self.dict,
                self.unicharset,
            );
            secondary.character_boundaries = boundaries.clone();
            secondary.decode_secondary(
                output,
                dict_ratio,
                cert_offset,
                worst_dict_cert,
                Some(charset),
                &boundaries,
                &self.excluded_unichars,
            );
            secondary.extract_symbol_choices(charset);
            for (j, mut choices) in secondary.ctc_choices.into_iter().enumerate() {
                if j < self.ctc_choices.len() {
                    self.ctc_choices[j].append(&mut choices);
                }
                if let Some(ex) = secondary.excluded_unichars.get(j).cloned() {
                    self.excluded_unichars[j].extend(ex);
                }
            }
        }
        if choice_mode == 1 {
            self.segment_timesteps_by_characters();
        }
        for word in words.iter_mut() {
            // The C++ CTC vector includes the word's leading space, so the
            // hOCR `CTC_symbol_choices` opens with it.
            let lead = usize::from(word.leading_space);
            let start = word.unichar_start.saturating_sub(lead);
            let count = word.unichar_ids.len() + lead;
            word.ctc_choices = self
                .ctc_choices
                .get(start..start + count)
                .map(|s| s.to_vec())
                .unwrap_or_default();
            if choice_mode == 1 {
                let seg = self
                    .segmented_timesteps
                    .get(start..start + count)
                    .map(|s| s.to_vec())
                    .unwrap_or_default();
                word.timesteps = seg.iter().flatten().cloned().collect();
                word.segmented_timesteps = seg;
            }
        }
    }

    pub fn extract_best_path_as_words(&self, charset: &Unicharset) -> Vec<ExtractedWord> {
        let (best, _) = self.extract_best_paths();
        let path = self.extract_path(best);
        let (unichar_ids, certs, ratings, xcoords, boundaries) =
            self.extract_path_as_unichar_ids(&path);
        let mut words = Vec::new();
        let num_ids = unichar_ids.len();
        let mut word_start = 0usize;
        let mut prev_space_cert = 0.0f32;
        while word_start < num_ids {
            let mut word_end = word_start + 1;
            while word_end < num_ids {
                // A word ends at a space, a start_of_word flag, or (for
                // top-choice perm) between two space-delimited chars.
                if unichar_ids[word_end] == UNICHAR_SPACE {
                    break;
                }
                let index = xcoords[word_end];
                if self.nodes[path[index]].start_of_word {
                    break;
                }
                if self.nodes[path[index]].permuter == TOP_CHOICE_PERM
                    && (!charset.is_space_delimited(unichar_ids[word_end])
                        || !charset.is_space_delimited(unichar_ids[word_end - 1]))
                {
                    break;
                }
                word_end += 1;
            }
            let mut space_cert = 0.0f32;
            if word_end < num_ids && unichar_ids[word_end] == UNICHAR_SPACE {
                space_cert = certs[word_end];
            }
            let leading_space = word_start > 0 && unichar_ids[word_start - 1] == UNICHAR_SPACE;
            let permuter = self.nodes[path[xcoords[word_end - 1]]].permuter;
            words.push(ExtractedWord {
                unichar_ids: unichar_ids[word_start..word_end].to_vec(),
                certs: certs[word_start..word_end].to_vec(),
                ratings: ratings[word_start..word_end].to_vec(),
                permuter,
                leading_space,
                space_certainty: space_cert.min(prev_space_cert),
                // The C++'s fake blobs span [boundaries[i], boundaries[i+1])
                // (recodebeam.cpp:647-655): the start of the word's first
                // character to the start of the one after its last, with the
                // array's final entry the full width.
                t_start: boundaries[word_start],
                t_end: boundaries[word_end.min(boundaries.len() - 1)],
                char_ts: boundaries[word_start..=word_end.min(boundaries.len() - 1)].to_vec(),
                unichar_start: word_start,
                ctc_choices: Vec::new(),
                segmented_timesteps: Vec::new(),
                timesteps: Vec::new(),
            });
            prev_space_cert = space_cert;
            if word_end < num_ids && unichar_ids[word_end] == UNICHAR_SPACE {
                word_end += 1;
            }
            word_start = word_end;
        }
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ccutil::unicharcompress::UnicharCompress;

    /// Recoder mirroring eng's layout: ids 0..4 (space/Joined/Broken/a/b)
    /// encode to codes [1,6,6,4,5] — Joined/Broken share the null code 6
    /// like eng's null 110. code_range = 7.
    fn eng_like_recoder() -> UnicharCompress {
        let map = [1i32, 6, 6, 4, 5];
        let codes: Vec<RecodedCharId> = map
            .iter()
            .map(|&c| {
                let mut r = RecodedCharId::default();
                r.set(0, c);
                r
            })
            .collect();
        let mut uc = UnicharCompress::default();
        uc.setup_direct(codes);
        uc
    }

    /// C++ order specials then chars: space=0, Joined=1, Broken=2, a=3, b=4.
    fn tiny_charset() -> Unicharset {
        let mut us = Unicharset::new();
        for b in [b"a", b"b"] {
            us.unichar_insert(b, false);
        }
        us
    }

    const SPACE_CODE: usize = 1;
    const A_CODE: usize = 4;
    const B_CODE: usize = 5;
    const NULL_CODE: usize = 6;
    const NCHAN: usize = 7;

    #[test]
    fn labels_decode_simple_repetition() {
        let rec = eng_like_recoder();
        let us = tiny_charset();
        let mut search = RecodeBeamSearch::new(&rec, NULL_CODE as i32, false, None, &us);
        let mut io = NetworkIO::default();
        io.resize_2d(false, 6, NCHAN as i32);
        let onehot = |t: usize, label: usize, io: &mut NetworkIO| {
            let mut row = vec![0.0f32; NCHAN];
            row[label] = 1.0;
            io.write_time_step(t, &row);
        };
        onehot(0, SPACE_CODE, &mut io); // space
        onehot(1, SPACE_CODE, &mut io); // space (repeat merges)
        onehot(2, A_CODE, &mut io); // a
        onehot(3, A_CODE, &mut io); // a (repeat merges)
        onehot(4, NULL_CODE, &mut io); // null
        onehot(5, NULL_CODE, &mut io); // null
        search.decode(&io, 2.25, -0.085, -20.05, Some(&us), 0);
        let (labels, xcoords) = search.extract_best_path_as_labels();
        // CTC: space once at t0, a at t2, nulls skipped; end = width.
        assert_eq!(labels, vec![SPACE_CODE as i32, A_CODE as i32]);
        assert_eq!(xcoords, vec![0, 2, 6]);
    }

    #[test]
    fn words_split_on_space() {
        let rec = eng_like_recoder();
        let us = tiny_charset();
        let mut search = RecodeBeamSearch::new(&rec, NULL_CODE as i32, false, None, &us);
        let mut io = NetworkIO::default();
        io.resize_2d(false, 6, NCHAN as i32);
        let onehot = |t: usize, label: usize, io: &mut NetworkIO| {
            let mut row = vec![0.0f32; NCHAN];
            row[label] = 1.0;
            io.write_time_step(t, &row);
        };
        onehot(0, SPACE_CODE, &mut io); // leading space
        onehot(1, SPACE_CODE, &mut io);
        onehot(2, A_CODE, &mut io); // a
        onehot(3, SPACE_CODE, &mut io); // separating space
        onehot(4, B_CODE, &mut io); // b
        onehot(5, NULL_CODE, &mut io);
        search.decode(&io, 2.25, -0.085, -20.05, Some(&us), 0);
        let words = search.extract_best_path_as_words(&us);
        // C++ ExtractBestPathAsWords keeps the leading space in the ids
        // stream, so the splits are ["<space>"], ["a"], ["b"].
        assert_eq!(words.len(), 3);
        assert_eq!(words[0].unichar_ids, vec![0]); // space
        assert_eq!(words[1].unichar_ids, vec![3]); // a
        assert!(words[1].leading_space);
        assert_eq!(words[2].unichar_ids, vec![4]); // b
        assert!(words[2].leading_space);
    }

    #[test]
    fn unichar_ids_merge_certainties() {
        let rec = eng_like_recoder();
        let us = tiny_charset();
        let mut search = RecodeBeamSearch::new(&rec, NULL_CODE as i32, false, None, &us);
        let mut io = NetworkIO::default();
        io.resize_2d(false, 2, NCHAN as i32);
        let mut a_row = vec![0.0f32; NCHAN];
        a_row[A_CODE] = 1.0;
        io.write_time_step(0, &a_row);
        io.write_time_step(1, &a_row);
        search.decode(&io, 2.25, -0.085, -20.05, Some(&us), 0);
        let (best, _) = search.extract_best_paths();
        let path = search.extract_path(best);
        let (ids, certs, ratings, _x, _b) = search.extract_path_as_unichar_ids(&path);
        assert_eq!(ids, vec![3]); // "a" appears once
        assert!(ratings[0] > 0.0); // rating = -sum(certainties), positive
        assert!(certs[0] <= 0.0);
    }
}
