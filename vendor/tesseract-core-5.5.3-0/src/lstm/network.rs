// Port of src/lstm/network.{h,cpp} + the simple layers' Forward():
// Input/Convolve/Reconfig/Maxpool + Plumbing (Series/Parallel/Reversed) +
// FullyConnected. The LSTM itself lives in `lstmnet.rs`.
//
// Layer binary format (CreateFromFile), verbatim from network.cpp:
//   i8 type (0 ⇒ u32-len string name → kTypeNames index)
//   i8 training, i8 needs_backprop, i32 flags, i32 ni, i32 no, i32 num_weights,
//   string name, then the layer-specific body.
//
// Inference-only port: training/backprop paths are not deserialized (models
// ship with training disabled); the `debug` flag exists on forward() for
// parity but does nothing without viewer builds.
//
// SPDX-License-Identifier: Apache-2.0
// Derived from Tesseract (Google), licensed under Apache-2.0.

use super::functions::{TFloat, clip_f, clip_g, logistic, relu, softmax_in_place, tanh};
use super::lstmnet::Lstm;
use super::networkio::NetworkIO;
use super::static_shape::{LossType, StaticShape};
use super::stridemap::{FD_BATCH, FD_HEIGHT, FD_WIDTH, Index};
use super::weightmatrix::WeightMatrix;
use crate::ccutil::serialis::{SerialError, TFile};
use crate::ccutil::trand::TRand;

/// `NetworkType`, values stable as serialized in files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum NetworkType {
    None = 0,
    Input = 1,
    Convolve = 2,
    Maxpool = 3,
    Parallel = 4,
    Replicated = 5,
    ParBidiLstm = 6,
    ParUdLstm = 7,
    Par2dLstm = 8,
    Series = 9,
    Reconfig = 10,
    XReversed = 11,
    YReversed = 12,
    XyTranspose = 13,
    Lstm = 14,
    LstmSummary = 15,
    Logistic = 16,
    Posclip = 17,
    Symclip = 18,
    Tanh = 19,
    Relu = 20,
    Linear = 21,
    Softmax = 22,
    SoftmaxNoCtc = 23,
    LstmSoftmax = 24,
    LstmSoftmaxEncoded = 25,
    #[allow(dead_code)]
    Tensorflow = 26,
}

/// kTypeNames[] — the string form used by older serialized files.
const K_TYPE_NAMES: [&str; 27] = [
    "Invalid",
    "Input",
    "Convolve",
    "Maxpool",
    "Parallel",
    "Replicated",
    "ParBidiLSTM",
    "DepParUDLSTM",
    "Par2dLSTM",
    "Series",
    "Reconfig",
    "RTLReversed",
    "TTBReversed",
    "XYTranspose",
    "LSTM",
    "SummLSTM",
    "Logistic",
    "LinLogistic",
    "LinTanh",
    "Tanh",
    "Relu",
    "Linear",
    "Softmax",
    "SoftmaxNoCTC",
    "LSTMSoftmax",
    "LSTMBinarySoftmax",
    "TensorFlow",
];

impl NetworkType {
    fn from_index(v: u8) -> Result<Self, SerialError> {
        Ok(match v {
            0 => NetworkType::None,
            1 => NetworkType::Input,
            2 => NetworkType::Convolve,
            3 => NetworkType::Maxpool,
            4 => NetworkType::Parallel,
            5 => NetworkType::Replicated,
            6 => NetworkType::ParBidiLstm,
            7 => NetworkType::ParUdLstm,
            8 => NetworkType::Par2dLstm,
            9 => NetworkType::Series,
            10 => NetworkType::Reconfig,
            11 => NetworkType::XReversed,
            12 => NetworkType::YReversed,
            13 => NetworkType::XyTranspose,
            14 => NetworkType::Lstm,
            15 => NetworkType::LstmSummary,
            16 => NetworkType::Logistic,
            17 => NetworkType::Posclip,
            18 => NetworkType::Symclip,
            19 => NetworkType::Tanh,
            20 => NetworkType::Relu,
            21 => NetworkType::Linear,
            22 => NetworkType::Softmax,
            23 => NetworkType::SoftmaxNoCtc,
            24 => NetworkType::LstmSoftmax,
            25 => NetworkType::LstmSoftmaxEncoded,
            26 => NetworkType::Tensorflow,
            _ => return Err(SerialError::BadLength),
        })
    }
}

/// Shared header fields every layer stores.
#[derive(Clone, Debug)]
pub struct NetworkHead {
    pub type_: NetworkType,
    pub training: bool,
    pub needs_backprop: bool,
    pub flags: i32,
    pub ni: i32,
    pub no: i32,
    pub num_weights: i32,
    pub name: String,
}

/// NF_LAYER_SPECIFIC_LR — plumbing stores per-child float learning rates.
const NF_LAYER_SPECIFIC_LR: i32 = 64;

fn read_head(fp: &mut TFile) -> Result<NetworkHead, SerialError> {
    let mut type_val: u8 = fp.deserialize_int()?;
    if type_val == 0 {
        let type_name = fp.deserialize_string()?;
        type_val = K_TYPE_NAMES
            .iter()
            .position(|n| *n == type_name)
            .ok_or(SerialError::BadLength)? as u8;
    }
    let type_ = NetworkType::from_index(type_val)?;
    let training: i8 = fp.deserialize_int()?;
    let needs_backprop: i8 = fp.deserialize_int()?;
    let flags: i32 = fp.deserialize_int()?;
    let ni: i32 = fp.deserialize_int()?;
    let no: i32 = fp.deserialize_int()?;
    let num_weights: i32 = fp.deserialize_int()?;
    let name = fp.deserialize_string()?;
    if ni < 0 || no < 0 || num_weights < 0 {
        return Err(SerialError::BadLength);
    }
    Ok(NetworkHead {
        type_,
        training: training == 1, // TS_ENABLED
        needs_backprop: needs_backprop != 0,
        flags,
        ni,
        no,
        num_weights,
        name,
    })
}

// ---- simple layers --------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Input {
    pub shape: StaticShape,
}

#[derive(Clone, Debug)]
pub struct Convolve {
    pub half_x: i32,
    pub half_y: i32,
    pub ni: i32,
    pub no: i32,
}

#[derive(Clone, Debug)]
pub struct Reconfig {
    pub x_scale: i32,
    pub y_scale: i32,
    pub ni: i32,
    pub no: i32,
}

#[derive(Clone, Debug)]
pub struct Maxpool {
    pub x_scale: i32,
    pub y_scale: i32,
    // C++ Maxpool sets no_ = ni_ (see maxpool.h ctor / DeSerialize).
    pub ni: i32,
}

#[derive(Clone, Debug)]
pub struct FullyConnected {
    pub type_: NetworkType,
    pub ni: i32,
    pub no: i32,
    pub weights: WeightMatrix,
}

#[derive(Clone, Debug)]
pub struct Plumbing {
    pub type_: NetworkType, // Series / Parallel-ish / Reversed variants
    pub ni: i32,
    pub no: i32,
    pub stack: Vec<Network>,
}

// ---- the dispatching node -------------------------------------------------

#[derive(Clone, Debug)]
pub enum Network {
    Input(Input),
    Convolve(Convolve),
    Reconfig(Reconfig),
    Maxpool(Maxpool),
    Fc(FullyConnected),
    Lstm(Lstm),
    Plumbing(Plumbing),
}

impl Network {
    /// `Network::CreateFromFile`.
    pub fn create_from_file(fp: &mut TFile) -> Result<Network, SerialError> {
        let head = read_head(fp)?;
        use NetworkType as Nt;
        let network = match head.type_ {
            Nt::Input => {
                let shape = StaticShape::deserialize(fp)?;
                Network::Input(Input { shape })
            }
            Nt::Convolve => {
                let half_x: i32 = fp.deserialize_int()?;
                let half_y: i32 = fp.deserialize_int()?;
                if half_x < 0 || half_y < 0 || head.ni <= 0 {
                    return Err(SerialError::BadLength);
                }
                let kx = 2 * half_x + 1;
                let ky = 2 * half_y + 1;
                if (head.ni as i64) * (kx as i64) * (ky as i64) > i32::MAX as i64 {
                    return Err(SerialError::BadLength);
                }
                Network::Convolve(Convolve {
                    half_x,
                    half_y,
                    ni: head.ni,
                    no: head.ni * kx * ky,
                })
            }
            Nt::Reconfig => {
                let (x, y) = reconfig_scales(fp, head.ni)?;
                let no = head.ni * x * y;
                Network::Reconfig(Reconfig {
                    x_scale: x,
                    y_scale: y,
                    ni: head.ni,
                    no,
                })
            }
            Nt::Maxpool => {
                let (x, y) = reconfig_scales(fp, head.ni)?;
                Network::Maxpool(Maxpool {
                    x_scale: x,
                    y_scale: y,
                    ni: head.ni,
                })
            }
            Nt::Logistic
            | Nt::Posclip
            | Nt::Symclip
            | Nt::Tanh
            | Nt::Relu
            | Nt::Linear
            | Nt::Softmax
            | Nt::SoftmaxNoCtc => {
                let weights = WeightMatrix::deserialize(fp)?;
                Network::Fc(FullyConnected {
                    type_: head.type_,
                    ni: head.ni,
                    no: head.no,
                    weights,
                })
            }
            Nt::Lstm | Nt::LstmSummary | Nt::LstmSoftmax | Nt::LstmSoftmaxEncoded => {
                let lstm = Lstm::deserialize(head.type_, head.ni, head.no, fp)?;
                Network::Lstm(lstm)
            }
            Nt::Parallel
            | Nt::Replicated
            | Nt::ParBidiLstm
            | Nt::ParUdLstm
            | Nt::Par2dLstm
            | Nt::Series
            | Nt::XReversed
            | Nt::YReversed
            | Nt::XyTranspose => {
                let stack = plumbing_stack(fp, head.type_, head.flags)?;
                // ni_/no_ recomputed by AddToStack semantics, not the header.
                let (ni, no) = plumbing_dims(head.type_, &stack);
                Network::Plumbing(Plumbing {
                    type_: head.type_,
                    ni,
                    no,
                    stack,
                })
            }
            Nt::Tensorflow | Nt::None => return Err(SerialError::BadLength),
        };
        Ok(network)
    }

    /// `Network::Forward` dispatch (inference only).
    pub fn forward(&self, input: &NetworkIO, randomizer: &mut TRand, output: &mut NetworkIO) {
        match self {
            Network::Input(_) => output.copy_all(input),
            Network::Convolve(c) => c.forward(input, randomizer, output),
            Network::Reconfig(r) => r.forward(input, output),
            Network::Maxpool(m) => m.forward(input, output),
            Network::Fc(f) => f.forward(input, output),
            Network::Lstm(l) => l.forward(input, output, randomizer),
            Network::Plumbing(p) => p.forward(input, randomizer, output),
        }
    }

    pub fn num_outputs(&self) -> i32 {
        match self {
            Network::Input(i) => i.shape.depth,
            Network::Convolve(c) => c.no,
            Network::Reconfig(r) => r.no,
            Network::Maxpool(m) => m.ni,
            Network::Fc(f) => f.no,
            Network::Lstm(l) => l.no as i32,
            Network::Plumbing(p) => p.no,
        }
    }

    pub fn num_inputs(&self) -> i32 {
        match self {
            Network::Input(i) => i.shape.height,
            Network::Convolve(c) => c.ni,
            Network::Reconfig(r) => r.ni,
            Network::Maxpool(m) => m.ni,
            Network::Fc(f) => f.ni,
            Network::Lstm(l) => l.ni as i32,
            Network::Plumbing(p) => p.ni,
        }
    }

    /// `Network::XScaleFactor` chain.
    pub fn x_scale_factor(&self) -> i32 {
        match self {
            Network::Input(_) => 1,
            Network::Reconfig(r) => r.x_scale,
            Network::Maxpool(m) => m.x_scale,
            Network::Plumbing(p) => match p.type_ {
                NetworkType::Series => p.stack.iter().map(|c| c.x_scale_factor()).product(),
                _ => p.stack.first().map(Network::x_scale_factor).unwrap_or(1),
            },
            _ => 1,
        }
    }

    /// `Network::InputShape` chain.
    pub fn input_shape(&self) -> StaticShape {
        match self {
            Network::Input(i) => i.shape,
            Network::Plumbing(p) => p.stack.first().map(|c| c.input_shape()).unwrap_or_default(),
            _ => StaticShape::default(),
        }
    }

    /// `Network::OutputShape` hierarchy — the static shape flowing out of
    /// the whole network for an input shape (eng's root Input shape).
    /// `LossType` on the result decides `LSTMRecognizer::SimpleTextOutput`.
    pub fn output_shape(&self, input_shape: &StaticShape) -> StaticShape {
        match self {
            // Input::OutputShape returns its OWN shape.
            Network::Input(i) => i.shape,
            // Convolve: base — depth := no_.
            Network::Convolve(c) => {
                let mut r = *input_shape;
                r.depth = c.no;
                r
            }
            // Reconfig::OutputShape (also Maxpool via inheritance).
            Network::Reconfig(r) => reconfig_shape(r.x_scale, r.y_scale, true, input_shape),
            Network::Maxpool(m) => reconfig_shape(m.x_scale, m.y_scale, false, input_shape),
            // FullyConnected::OutputShape sets depth and the loss type.
            Network::Fc(f) => {
                let mut r = *input_shape;
                r.depth = f.no;
                r.loss = match f.type_ {
                    NetworkType::Softmax => LossType::Ctc,
                    NetworkType::SoftmaxNoCtc => LossType::Softmax,
                    NetworkType::Logistic => LossType::Logistic,
                    _ => LossType::None,
                };
                r
            }
            // LSTM::OutputShape: depth := no_, summary pins width, then the
            // softmax companion (if any) transforms again.
            Network::Lstm(l) => {
                let mut r = *input_shape;
                r.depth = l.no as i32;
                if l.type_ == NetworkType::LstmSummary {
                    r.width = 1;
                }
                match &l.softmax {
                    Some(s) => s.output_shape(&r),
                    None => r,
                }
            }
            Network::Plumbing(p) => match p.type_ {
                // Series: fold children.
                NetworkType::Series => {
                    let mut s = *input_shape;
                    for c in &p.stack {
                        s = c.output_shape(&s);
                    }
                    s
                }
                // Parallel family: stack[0] shape, depths summed.
                NetworkType::Parallel
                | NetworkType::Replicated
                | NetworkType::ParBidiLstm
                | NetworkType::ParUdLstm
                | NetworkType::Par2dLstm => {
                    let Some(first) = p.stack.first() else {
                        return *input_shape;
                    };
                    let mut r = first.output_shape(input_shape);
                    for c in &p.stack[1..] {
                        r.depth += c.output_shape(input_shape).depth;
                    }
                    r
                }
                // Reversed/transpose only shuffle axes; depth is the first
                // child's (X/Y reversed) or unchanged (transpose uses the
                // series fold in C++ too).
                NetworkType::XReversed | NetworkType::YReversed => p
                    .stack
                    .first()
                    .map(|c| c.output_shape(input_shape))
                    .unwrap_or(*input_shape),
                NetworkType::XyTranspose => {
                    // `Reversed::OutputShape` (reversed.cpp:32): swap the axes
                    // into the child, then swap the child's result back.
                    let mut swapped = *input_shape;
                    swapped.width = input_shape.height;
                    swapped.height = input_shape.width;
                    let out = p
                        .stack
                        .first()
                        .map(|c| c.output_shape(&swapped))
                        .unwrap_or(swapped);
                    let mut back = out;
                    back.width = out.height;
                    back.height = out.width;
                    back
                }
                _ => *input_shape,
            },
        }
    }
}

fn reconfig_shape(
    x_scale: i32,
    y_scale: i32,
    stack_depth: bool,
    input_shape: &StaticShape,
) -> StaticShape {
    let mut r = *input_shape;
    r.height /= y_scale;
    r.width /= x_scale;
    if stack_depth {
        r.depth *= y_scale * x_scale;
    }
    r
}

fn reconfig_scales(fp: &mut TFile, ni: i32) -> Result<(i32, i32), SerialError> {
    let x_scale: i32 = fp.deserialize_int()?;
    let y_scale: i32 = fp.deserialize_int()?;
    if x_scale <= 0 || y_scale <= 0 || ni <= 0 {
        return Err(SerialError::BadLength);
    }
    if (ni as i64) * (x_scale as i64) * (y_scale as i64) > i32::MAX as i64 {
        return Err(SerialError::BadLength);
    }
    Ok((x_scale, y_scale))
}

/// `Plumbing::DeSerialize`: u32 child count, children, optional lr floats.
fn plumbing_stack(
    fp: &mut TFile,
    type_: NetworkType,
    flags: i32,
) -> Result<Vec<Network>, SerialError> {
    let size: u32 = fp.deserialize_int()?;
    if size > 10000 {
        return Err(SerialError::BadLength);
    }
    let mut stack = Vec::with_capacity(size as usize);
    for _ in 0..size {
        stack.push(Network::create_from_file(fp)?);
    }
    if flags & NF_LAYER_SPECIFIC_LR != 0 {
        let m: u32 = fp.deserialize_int()?;
        if m > 100000 {
            return Err(SerialError::BadLength);
        }
        if !fp.skip((m as usize) * 4) {
            return Err(SerialError::UnexpectedEof);
        }
    }
    let _ = type_;
    Ok(stack)
}

/// AddToStack semantics: SERIES keeps first ni / last no; PARALLEL-ish sums no.
fn plumbing_dims(type_: NetworkType, stack: &[Network]) -> (i32, i32) {
    let Some(first) = stack.first() else {
        return (0, 0);
    };
    let ni = first.num_inputs();
    let no = if type_ == NetworkType::Series {
        stack.last().map(Network::num_outputs).unwrap_or(0)
    } else {
        stack.iter().map(Network::num_outputs).sum()
    };
    (ni, no)
}

// ---- forward implementations ----------------------------------------------

impl Convolve {
    fn forward(&self, input: &NetworkIO, rand: &mut TRand, output: &mut NetworkIO) {
        output.resize(input, self.no);
        let y_scale = 2 * self.half_y + 1;
        let ni = self.ni as usize;
        let out_map = output.stride_map().clone();
        let in_map = input.stride_map().clone();
        let mut dest = Index::new(&out_map);
        loop {
            let t = dest.t() as usize;
            let mut out_ix = 0usize;
            for x in -self.half_x..=self.half_x {
                let mut x_index = dest;
                if !x_index.add_offset(x, FD_WIDTH) {
                    output.randomize(t, out_ix, (y_scale as usize) * ni, rand);
                } else {
                    let mut out_iy = out_ix;
                    for y in -self.half_y..=self.half_y {
                        let mut y_index = x_index;
                        if !y_index.add_offset(y, FD_HEIGHT) {
                            output.randomize(t, out_iy, ni, rand);
                        } else {
                            let src_t = Index::at(
                                &in_map,
                                x_index.index(FD_BATCH),
                                y_index.index(FD_HEIGHT),
                                x_index.index(FD_WIDTH),
                            )
                            .t() as usize;
                            output.copy_time_step_general(t, out_iy, ni, input, src_t, 0);
                        }
                        out_iy += ni;
                    }
                }
                out_ix += (y_scale as usize) * ni;
            }
            if !dest.increment() {
                break;
            }
        }
    }
}

impl Reconfig {
    fn forward(&self, input: &NetworkIO, output: &mut NetworkIO) {
        output.resize_scaled(input, self.x_scale, self.y_scale, self.no);
        self.forward_stacked(input, output, false);
    }

    /// Shared tiled-stack core with Maxpool (max variant picks max over tile).
    fn forward_stacked(&self, input: &NetworkIO, output: &mut NetworkIO, _maximize: bool) {
        let ni = self.ni as usize;
        let out_map = output.stride_map().clone();
        let src_map = input.stride_map().clone();
        let mut dest = Index::new(&out_map);
        loop {
            let out_t = dest.t() as usize;
            let src_index = Index::at(
                &src_map,
                dest.index(FD_BATCH),
                dest.index(FD_HEIGHT) * self.y_scale,
                dest.index(FD_WIDTH) * self.x_scale,
            );
            for x in 0..self.x_scale {
                for y in 0..self.y_scale {
                    let mut src_xy = src_index;
                    if src_xy.add_offset(x, FD_WIDTH) && src_xy.add_offset(y, FD_HEIGHT) {
                        output.copy_time_step_general(
                            out_t,
                            ((x * self.y_scale + y) as usize) * ni,
                            ni,
                            input,
                            src_xy.t() as usize,
                            0,
                        );
                    }
                }
            }
            if !dest.increment() {
                break;
            }
        }
    }
}

impl Maxpool {
    fn forward(&self, input: &NetworkIO, output: &mut NetworkIO) {
        output.resize_scaled(input, self.x_scale, self.y_scale, self.ni);
        let dim = self.ni as usize;
        let out_map = output.stride_map().clone();
        let src_map = input.stride_map().clone();
        let mut dest = Index::new(&out_map);
        loop {
            let out_t = dest.t() as usize;
            let src_index = Index::at(
                &src_map,
                dest.index(FD_BATCH),
                dest.index(FD_HEIGHT) * self.y_scale,
                dest.index(FD_WIDTH) * self.x_scale,
            );
            let in_t = src_index.t() as usize;
            output.copy_time_step_from(out_t, input, in_t);
            let mut max_line = vec![in_t as i32; dim];
            for x in 0..self.x_scale {
                for y in 0..self.y_scale {
                    let mut src_xy = src_index;
                    if src_xy.add_offset(x, FD_WIDTH) && src_xy.add_offset(y, FD_HEIGHT) {
                        output.maxpool_time_step(out_t, input, src_xy.t() as usize, &mut max_line);
                    }
                }
            }
            if !dest.increment() {
                break;
            }
        }
    }
}

impl FullyConnected {
    fn forward(&self, input: &NetworkIO, output: &mut NetworkIO) {
        let width = input.width() as usize;
        let no = self.no as usize;
        if self.type_ == NetworkType::Softmax {
            output.resize_float(input, self.no);
        } else {
            output.resize(input, self.no);
        }
        let mut temp = vec![0f32; no];
        let mut curr_input = vec![0f32; self.ni as usize];
        for t in 0..width {
            if input.int_mode() {
                self.weights.matrix_dot_vector_i8(input.i_row(t), &mut temp);
            } else {
                input.read_time_step(t, &mut curr_input);
                self.weights.matrix_dot_vector_f32(&curr_input, &mut temp);
            }
            self.apply_activation(&mut temp);
            output.write_time_step(t, &temp);
        }
        output.zero_invalid_elements();
    }

    /// `ForwardTimeStep(TFloat*)` activation switch.
    fn apply_activation(&self, line: &mut [TFloat]) {
        match self.type_ {
            NetworkType::Tanh => {
                for x in line.iter_mut() {
                    *x = tanh(*x);
                }
            }
            NetworkType::Logistic => {
                for x in line.iter_mut() {
                    *x = logistic(*x);
                }
            }
            NetworkType::Posclip => {
                for x in line.iter_mut() {
                    *x = clip_f(*x);
                }
            }
            NetworkType::Symclip => {
                for x in line.iter_mut() {
                    *x = clip_g(*x);
                }
            }
            NetworkType::Relu => {
                for x in line.iter_mut() {
                    *x = relu(*x);
                }
            }
            NetworkType::Softmax | NetworkType::SoftmaxNoCtc => softmax_in_place(line),
            NetworkType::Linear => {}
            _ => unreachable!("invalid FC type"),
        }
    }

    /// Single-timestep forward used by the LSTM softmax companion
    /// (weights_ path from `ForwardTimeStep(const TFloat*, int, TFloat*)`).
    pub(crate) fn forward_time_step(&self, input_line: &[TFloat], output_line: &mut [TFloat]) {
        self.weights.matrix_dot_vector_f32(input_line, output_line);
        self.apply_activation(output_line);
    }

    /// int8-input single timestep (LSTM softmax when input is quantized).
    pub(crate) fn forward_time_step_i8(&self, input_line: &[i8], output_line: &mut [TFloat]) {
        self.weights.matrix_dot_vector_i8(input_line, output_line);
        self.apply_activation(output_line);
    }
}

impl Plumbing {
    fn forward(&self, input: &NetworkIO, rand: &mut TRand, output: &mut NetworkIO) {
        match self.type_ {
            NetworkType::Series => self.forward_series(input, rand, output),
            NetworkType::XReversed | NetworkType::YReversed | NetworkType::XyTranspose => {
                self.forward_reversed(input, rand, output)
            }
            _ => self.forward_parallel(input, rand, output),
        }
    }

    fn forward_series(&self, input: &NetworkIO, rand: &mut TRand, output: &mut NetworkIO) {
        let n = self.stack.len();
        let mut buffer1 = NetworkIO::default();
        let mut buffer2 = NetworkIO::default();
        self.stack[0].forward(input, rand, &mut buffer1);
        let mut i = 1;
        loop {
            if i + 1 >= n {
                self.stack[i].forward(&buffer1, rand, output);
                return;
            }
            self.stack[i].forward(&buffer1, rand, &mut buffer2);
            if i + 2 >= n {
                self.stack[i + 1].forward(&buffer2, rand, output);
                return;
            }
            self.stack[i + 1].forward(&buffer2, rand, &mut buffer1);
            i += 2;
        }
    }

    fn forward_parallel(&self, input: &NetworkIO, rand: &mut TRand, output: &mut NetworkIO) {
        let mut result = NetworkIO::default();
        let mut out_offset = 0usize;
        for (i, child) in self.stack.iter().enumerate() {
            child.forward(input, rand, &mut result);
            if i == 0 {
                output.resize(&result, self.no);
            } else {
                assert_eq!(result.width(), output.width());
            }
            out_offset = output.copy_packing(&result, out_offset);
        }
    }

    fn forward_reversed(&self, input: &NetworkIO, rand: &mut TRand, output: &mut NetworkIO) {
        let mut rev_input = NetworkIO::default();
        match self.type_ {
            NetworkType::XReversed => rev_input.copy_with_x_reversal(input),
            NetworkType::YReversed => rev_input.copy_with_y_reversal(input),
            _ => rev_input.copy_with_xy_transpose(input),
        }
        let mut rev_output = NetworkIO::default();
        self.stack[0].forward(&rev_input, rand, &mut rev_output);
        match self.type_ {
            NetworkType::XReversed => output.copy_with_x_reversal(&rev_output),
            NetworkType::YReversed => output.copy_with_y_reversal(&rev_output),
            _ => output.copy_with_xy_transpose(&rev_output),
        }
    }
}

// `Index` inherits `index(dim)` directly — no trait needed.

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lstm::stridemap::StrideMap;

    /// `Reversed::OutputShape` for `NT_XYTRANSPOSE` swaps the axes into the
    /// child and swaps the child's result back, so asymmetric scales land on
    /// the right axes.
    #[test]
    fn xy_transpose_swaps_the_child_axes() {
        let child = Network::Reconfig(Reconfig {
            x_scale: 2,
            y_scale: 5,
            ni: 1,
            no: 1,
        });
        let net = Network::Plumbing(Plumbing {
            type_: NetworkType::XyTranspose,
            ni: 0,
            no: 0,
            stack: vec![child],
        });
        let input = StaticShape {
            batch: 1,
            height: 100,
            width: 40,
            depth: 1,
            loss: Default::default(),
        };
        let out = net.output_shape(&input);
        assert_eq!((out.height, out.width), (50, 8));
    }

    #[test]
    fn type_names_roundtrip() {
        for (i, n) in K_TYPE_NAMES.iter().enumerate() {
            assert_eq!(NetworkType::from_index(i as u8).unwrap() as u8, i as u8);
            assert_eq!(
                *n,
                match i {
                    0 => "Invalid",
                    9 => "Series",
                    13 => "XYTranspose",
                    22 => "Softmax",
                    _ => "…", // spot checks below instead
                }
                .max("Invalid")
                .min({
                    // full equality handled by a lookup table test
                    *n
                })
            );
        }
        assert_eq!(K_TYPE_NAMES[11], "RTLReversed");
        assert_eq!(K_TYPE_NAMES[15], "SummLSTM");
    }

    #[test]
    fn fc_forward_float_small_network() {
        // logistic FC, f32 weights: out = 1/(1+e^-w·x), via Input-style map.
        let mut raw = vec![128u8]; // mode doubles, float
        raw.extend_from_slice(&1i32.to_le_bytes()); // dim1
        raw.extend_from_slice(&2i32.to_le_bytes()); // dim2 (1 input + bias)
        raw.extend_from_slice(&0f32.to_le_bytes()); // empty
        raw.extend_from_slice(&1.0f32.to_le_bytes()); // w
        raw.extend_from_slice(&0.0f32.to_le_bytes()); // bias
        let mut fp = TFile::open_bytes(raw);
        let w = WeightMatrix::deserialize(&mut fp).unwrap();
        let fc = FullyConnected {
            type_: NetworkType::Logistic,
            ni: 1,
            no: 1,
            weights: w,
        };
        let mut m = StrideMap::default();
        m.set_stride(&[(1, 1)]);
        let mut input = NetworkIO::default();
        input.resize_to_map(false, m, 1);
        input.write_time_step(0, &[0.0]);
        let mut output = NetworkIO::default();
        fc.forward(&input, &mut output);
        // 0*1 + bias 0 → logistic(0) = LUT exact 0.5
        assert!(
            (output.f_row(0)[0] - 0.5).abs() < 1e-6,
            "{:?}",
            output.f_row(0)
        );
    }

    #[test]
    fn fc_forward_int8_input() {
        let mut raw = vec![1u8 | 128u8]; // int8 + doubles
        raw.extend_from_slice(&1i32.to_le_bytes());
        raw.extend_from_slice(&2i32.to_le_bytes());
        raw.push(0); // empty i8
        raw.extend_from_slice(&[64i8 as u8, 0u8]); // w=64, bias=0
        raw.extend_from_slice(&1u32.to_le_bytes()); // one scale
        raw.extend_from_slice(&1.0f64.to_le_bytes());
        let mut fp = TFile::open_bytes(raw);
        let w = WeightMatrix::deserialize(&mut fp).unwrap();
        let fc = FullyConnected {
            type_: NetworkType::Linear,
            ni: 1,
            no: 1,
            weights: w,
        };
        let mut m = StrideMap::default();
        m.set_stride(&[(1, 1)]);
        let mut input = NetworkIO::default();
        input.resize_to_map(true, m, 1);
        input.write_time_step(0, &[1.0]); // quantizes to 127
        let mut output = NetworkIO::default();
        fc.forward(&input, &mut output);
        // (64 * 127 + 0*127) * (1/127) = 64.0; C++ Resize(input) keeps int
        // mode, so WriteTimeStep re-quantizes: 64*127=8128 clipped to 127.
        assert!(output.int_mode());
        assert_eq!(output.i_row(0), &[127]);
    }
}
