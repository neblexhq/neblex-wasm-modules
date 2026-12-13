//! Port of `src/dict/*` — DAWG dictionary runtime (loading + edge
//! traversal), the in-memory word/pattern trie used by the LSTM dictionary,
//! and the transition function the beam search calls.

pub mod dawg;
pub mod runtime;
pub mod trie;

pub use dawg::{Dawg, SquishedDawg};
pub use runtime::{DawgPosition, DawgPositionVector, DawgType, Dict, UserDictOptions};
pub use trie::{RtlReversePolicy, Trie};
