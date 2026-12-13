// Port of src/lstm/lstm.{h,cpp} — the LSTM block forward pass (inference).
//
// Eng/fast models are 1-D LSTMs with int8 gate weights; the 2-D (GFS) path
// is deserialized faithfully but forward() rejects it (no shipped fast/best
// eng model uses 2-D; revisit in M2 if a corpus demands it).
//
// Gate semantics verbatim from LSTM::Forward (lstm.cpp:291), including:
//  * source_ row = [ input features | softmax feedback (nf) | previous
//    curr_output (quantized through NetworkIO) | 2-D outputs ],
//  * CI: tanh, GI/GF1/GO: logistic LUTs (gate order CI, GI, GF1, GO, GFS),
//  * state *= GF1; state += CI*GI; clip ±100; output = tanh(state)*GO,
//  * curr_state/curr_output reset at every row end (FD_WIDTH last),
//  * NT_LSTM_SUMMARY emits one vector per row end (x reduced to 1).
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::functions::{TFloat, ceil_log2, logistic, tanh};
use super::network::{Network, NetworkType};
use super::networkio::NetworkIO;
use super::stridemap::{FD_BATCH, FD_HEIGHT, FD_WIDTH, Index};
use super::weightmatrix::WeightMatrix;
use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::trand::{TRand, clip_to_range};

const K_STATE_CLIP: TFloat = 100.0;

#[derive(Clone, Debug)]
pub struct Lstm {
    pub type_: NetworkType,
    pub ni: usize,
    pub no: usize,
    pub na: usize,
    pub ns: usize,
    pub nf: usize,
    pub is_2d: bool,
    /// Gate weights in WT order: CI, GI, GF1, GO[, GFS].
    pub gate_weights: Vec<WeightMatrix>,
    /// Softmax companion (only `NT_LSTM_SOFTMAX[_ENCODED]`).
    pub softmax: Option<Box<Network>>,
}

impl Lstm {
    /// `LSTM::DeSerialize` — na, nf from type, gate matrices (GFS only if
    /// the file's na implies 2-D), softmax companion for softmax types.
    pub fn deserialize(
        type_: NetworkType,
        ni: i32,
        no: i32,
        fp: &mut TFile,
    ) -> Result<Self, SerialError> {
        let na = fp.deserialize_int::<i32>()? as usize;
        let nf = match type_ {
            NetworkType::LstmSoftmax => no as usize,
            NetworkType::LstmSoftmaxEncoded => ceil_log2(no as u32) as usize,
            _ => 0,
        };
        let ni = ni as usize;
        let no = no as usize;
        let mut is_2d = false;
        let mut ns = 0usize;
        let mut gate_weights = Vec::with_capacity(5);
        for w in 0..5 {
            if w == 4 && !is_2d {
                continue;
            }
            let wm = WeightMatrix::deserialize(fp)?;
            if w == 0 {
                ns = wm.num_outputs().max(0) as usize;
                is_2d = na - nf == ni + 2 * ns;
            }
            gate_weights.push(wm);
        }
        let softmax = match type_ {
            NetworkType::LstmSoftmax | NetworkType::LstmSoftmaxEncoded => {
                Some(Box::new(Network::create_from_file(fp)?))
            }
            _ => None,
        };
        Ok(Lstm {
            type_,
            ni,
            no,
            na,
            ns,
            nf,
            is_2d,
            gate_weights,
            softmax,
        })
    }

    /// `LSTM::Forward` (inference path).
    pub fn forward(&self, input: &NetworkIO, output: &mut NetworkIO, _rand: &mut TRand) {
        assert!(!self.is_2d, "2-D LSTM forward not supported yet");
        let ns = self.ns;
        let na = self.na;
        // Output sizing exactly like C++.
        if self.softmax.is_some() {
            output.resize_float(input, self.no as i32);
        } else if self.type_ == NetworkType::LstmSummary {
            output.resize_x_to1(input, self.no as i32);
        } else {
            output.resize(input, self.no as i32);
        }
        // source_ carries [ni | nf | ns] features, same mode as input.
        let mut source = NetworkIO::default();
        source.resize(input, na as i32);

        let mut temp_ci = vec![0f32; ns];
        let mut temp_gi = vec![0f32; ns];
        let mut temp_gf = vec![0f32; ns];
        let mut temp_go = vec![0f32; ns];
        let mut curr_state = vec![0f32; ns];
        let mut curr_output = vec![0f32; ns];
        let mut curr_input = vec![0f32; na];
        // Softmax companion buffers.
        let mut softmax_output = vec![0f32; self.no];
        let mut int_output = NetworkIO::default();
        if let Some(Network::Fc(_)) = self.softmax.as_deref() {
            if input.int_mode() {
                int_output.resize_2d(true, 1, ns as i32);
            }
        }

        let input_map = input.stride_map().clone();
        let out_map = output.stride_map().clone();
        let mut src_index = Index::new(&input_map);
        let mut dest = Index::new(&out_map);
        loop {
            let t = src_index.t() as usize;
            // Assemble the source row.
            source.copy_time_step_general(t, 0, self.ni, input, t, 0);
            if self.nf > 0 {
                source.write_time_step_part(t, self.ni, self.nf, &softmax_output);
            }
            let off = self.ni + self.nf;
            source.write_time_step_part(t, off, ns, &curr_output);
            if !source.int_mode() {
                source.read_time_step(t, &mut curr_input);
            }
            // Gates (matrix order: CI, GI, GF1, GO).
            let (ci, gi, gf, go) = (
                &self.gate_weights[0],
                &self.gate_weights[1],
                &self.gate_weights[2],
                &self.gate_weights[3],
            );
            if source.int_mode() {
                let row = source.i_row(t);
                ci.matrix_dot_vector_i8(row, &mut temp_ci);
                gi.matrix_dot_vector_i8(row, &mut temp_gi);
                gf.matrix_dot_vector_i8(row, &mut temp_gf);
                go.matrix_dot_vector_i8(row, &mut temp_go);
            } else {
                ci.matrix_dot_vector_f32(&curr_input, &mut temp_ci);
                gi.matrix_dot_vector_f32(&curr_input, &mut temp_gi);
                gf.matrix_dot_vector_f32(&curr_input, &mut temp_gf);
                go.matrix_dot_vector_f32(&curr_input, &mut temp_go);
            }
            for i in 0..ns {
                temp_ci[i] = tanh(temp_ci[i]);
                temp_gi[i] = logistic(temp_gi[i]);
                temp_gf[i] = logistic(temp_gf[i]);
                temp_go[i] = logistic(temp_go[i]);
            }
            // State update.
            for i in 0..ns {
                curr_state[i] *= temp_gf[i];
                curr_state[i] += temp_ci[i] * temp_gi[i];
                curr_state[i] = clip_to_range(curr_state[i], -K_STATE_CLIP, K_STATE_CLIP);
                curr_output[i] = tanh(curr_state[i]) * temp_go[i];
            }
            // Emission.
            if self.softmax.is_some() {
                let sm = self.softmax.as_deref().unwrap();
                if input.int_mode() {
                    if let Network::Fc(fc) = sm {
                        int_output.write_time_step(0, &curr_output);
                        fc.forward_time_step_i8(int_output.i_row(0), &mut softmax_output);
                    }
                } else if let Network::Fc(fc) = sm {
                    fc.forward_time_step(&curr_output, &mut softmax_output);
                }
                output.write_time_step(t, &softmax_output);
                if self.type_ == NetworkType::LstmSoftmaxEncoded {
                    code_in_binary(self.no, self.nf, &mut softmax_output);
                }
            } else if self.type_ == NetworkType::LstmSummary {
                if src_index.is_last(FD_WIDTH) {
                    output.write_time_step(dest.t() as usize, &curr_output);
                    dest.increment();
                }
            } else {
                output.write_time_step(t, &curr_output);
            }
            // Row-end resets (recurrence restarts per row).
            if src_index.is_last(FD_WIDTH) {
                curr_state.iter_mut().for_each(|v| *v = 0.0);
                curr_output.iter_mut().for_each(|v| *v = 0.0);
            }
            if !src_index.increment() {
                break;
            }
        }
        let _ = (FD_BATCH, FD_HEIGHT);
    }
}

/// `CodeInBinary`: write argmax index in binary into the first nf slots.
fn code_in_binary(n: usize, nf: usize, vec: &mut [TFloat]) {
    if nf == 0 || n < nf {
        return;
    }
    let mut index = 0usize;
    let mut best = vec[0];
    for (i, &x) in vec.iter().enumerate().take(n) {
        if x > best {
            best = x;
            index = i;
        }
    }
    let mut mask = 1usize;
    for slot in vec.iter_mut().take(nf) {
        *slot = if index & mask != 0 { 1.0 } else { 0.0 };
        mask *= 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lstm::stridemap::StrideMap;

    /// Hand-built 1-D LSTM: ni=1, ns=1 (gates are f32 mode), 2 timesteps.
    fn tiny_lstm() -> Lstm {
        // na = ni + ns = 2, so each gate matrix is (outputs=1)x(inputs=2+1 bias)
        let mut gates = Vec::new();
        for gate in 0..4 {
            let mut raw = vec![128u8];
            raw.extend_from_slice(&1i32.to_le_bytes()); // dim1 ns
            raw.extend_from_slice(&3i32.to_le_bytes()); // dim2 na+1
            raw.extend_from_slice(&0f32.to_le_bytes()); // empty
            let w: [f32; 3] = match gate {
                0 => [1.0, 0.0, 0.0], // CI
                1 => [0.0, 0.0, 0.0], // GI const 0 → LUT 0.5
                2 => [0.0, 0.0, 0.0], // GF const 0 → 0.5
                _ => [0.0, 0.0, 0.0], // GO const 0 → 0.5
            };
            for v in w {
                raw.extend_from_slice(&v.to_le_bytes());
            }
            let mut fp = TFile::open_bytes(raw);
            gates.push(WeightMatrix::deserialize(&mut fp).unwrap());
        }
        Lstm {
            type_: NetworkType::Lstm,
            ni: 1,
            no: 1,
            na: 2,
            ns: 1,
            nf: 0,
            is_2d: false,
            gate_weights: gates,
            softmax: None,
        }
    }

    #[test]
    fn lstm_forward_float_path() {
        let l = tiny_lstm();
        let mut m = StrideMap::default();
        m.set_stride(&[(1, 2)]);
        let mut input = NetworkIO::default();
        input.resize_to_map(false, m, 1);
        input.write_time_step(0, &[0.0]);
        input.write_time_step(1, &[0.0]);
        let mut output = NetworkIO::default();
        let mut rand = TRand::default();
        l.forward(&input, &mut output, &mut rand);
        // t0: CI=tanh(0)=0, GI=GF=GO=0.5; state = 0*0.5 + 0*0.5 = 0; out = tanh(0)*0.5=0
        assert_eq!(output.f_row(0)[0], 0.0);
        // t1 same (input 0, prev out 0)
        assert_eq!(output.f_row(1)[0], 0.0);
    }

    #[test]
    fn lstm_recurrence_flows() {
        // Make GI constant 1.0 (bias 1.0) via weights so state accumulates CI.
        let mut l = tiny_lstm();
        // rebuild GI weights: [0,0, bias=4] logistic LUT(4)≈0.982
        let mut raw = vec![128u8];
        raw.extend_from_slice(&1i32.to_le_bytes());
        raw.extend_from_slice(&3i32.to_le_bytes());
        raw.extend_from_slice(&0f32.to_le_bytes());
        for v in [0f32, 0.0, 4.0] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        let mut fp = TFile::open_bytes(raw);
        l.gate_weights[1] = WeightMatrix::deserialize(&mut fp).unwrap();

        let mut m = StrideMap::default();
        m.set_stride(&[(1, 2)]);
        let mut input = NetworkIO::default();
        input.resize_to_map(false, m, 1);
        input.write_time_step(0, &[2.0]); // CI = tanh(2)≈0.964
        input.write_time_step(1, &[0.0]);
        let mut output = NetworkIO::default();
        let mut rand = TRand::default();
        l.forward(&input, &mut output, &mut rand);
        // t0: CI = tanh(2)≈0.9640, GI = LUT logistic(4)≈0.9820, GF=GO=0.5 →
        // state ≈ 0.9467, out = tanh(state)*0.5 ≈ 0.3687
        assert!(output.f_row(0)[0] > 0.3, "out={}", output.f_row(0)[0]);
        // t1: recurrence — GF keeps half of the old state
        assert!(output.f_row(1)[0] != 0.0);
    }

    #[test]
    fn summary_emits_per_row() {
        // 2 rows × 3 cols; summary LSTM outputs 1 vector per row.
        let mut l = tiny_lstm();
        l.type_ = NetworkType::LstmSummary;
        let mut m = StrideMap::default();
        m.set_stride(&[(2, 3)]);
        let mut input = NetworkIO::default();
        input.resize_to_map(false, m, 1);
        for t in 0..6 {
            input.write_time_step(t, &[(t as f32) * 0.1]);
        }
        let mut output = NetworkIO::default();
        let mut rand = TRand::default();
        l.forward(&input, &mut output, &mut rand);
        assert_eq!(output.width(), 2); // h rows, x reduced to 1
    }

    #[test]
    fn code_in_binary_basic() {
        let mut v = [0.1f32, 0.9, 0.2, 0.0, 0.0, 0.0, 0.0];
        code_in_binary(3, 2, &mut v);
        // best index 1 → bits 1,0
        assert_eq!(&v[..2], &[1.0, 0.0]);
    }
}
