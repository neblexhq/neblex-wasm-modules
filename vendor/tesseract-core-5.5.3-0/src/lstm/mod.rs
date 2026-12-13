//! Port of `src/lstm/*` — the neural network engine.
//!
//! Module map against the C++ tree:
//! - [`functions`] — activation LUTs (Tanh/Logistic tables, bit-exact)
//! - [`weightmatrix`] — float/int8 weight storage + matrix-vector kernels
//! - [`networkio`] — NetworkIO activation buffers (int8 + f32 modes)
//! - [`network`] — base class, layer registry (CreateFromFile) and the
//!   simple layers' forwards: Input/Convolve/Reconfig/Maxpool, the
//!   Series/Parallel/Reversed plumbing, FullyConnected
//! - [`lstmnet`] — the LSTM block forward
//! - [`input`] — line-image rasterization into the input layer
//!   (FromPixes/Copy2DImage)
//! - [`static_shape`], [`stridemap`] — tensor shape and stride bookkeeping
//! - [`recodebeam`] — CTC beam search over the recoded code lattice
//! - [`recognizer`] — model loading and line recognition

pub mod functions;
pub mod input;
pub mod lstmnet;
pub mod network;
pub mod networkio;
pub mod recodebeam;
pub mod recognizer;
pub mod static_shape;
pub mod stridemap;
pub mod weightmatrix;
