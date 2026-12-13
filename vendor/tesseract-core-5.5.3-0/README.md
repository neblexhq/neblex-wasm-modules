# tesseract-rust

A pure-Rust port of [Tesseract OCR](https://github.com/tesseract-ocr/tesseract)
5.5.3, with two entry points:

- **`tesseract`** — a CLI that accepts the same arguments and writes the same
  output files as the C++ program, so existing scripts can switch to it
  unchanged.
- **`tesseract-core`** — the engine as a library, for native use and
  WebAssembly.

Every module is ported from the corresponding C++ source and checked against a
self-built tesseract 5.5.3 reference (the "oracle"): bit-exact comparisons for
parsers, binarization and layout, golden files for recognition output.

## Status

Supported today, with the `eng` LSTM model:

- Page segmentation modes 0–13: orientation and script detection only,
  automatic page segmentation with OSD, full page, column, block, vertical
  block, line, word, circled word, character, sparse text (with and without
  OSD) and raw line.
- PSM 0 uses the legacy static classifier in `osd.traineddata` and writes the
  `.osd` record and no other renderer. PSM 1/12 load the same model for their
  OSD stage, including quarter-turn/180° orientation correction, the
  weak-margin/CJK rules and the orientation-3 box geometry.
- The PSM 2 layout-only special path: one image, the four orientation values
  on stderr, and no output file.
- All ten renderers: txt, hOCR, TSV, ALTO, PAGE XML, PDF, UNLV, box, LSTM box,
  WordStr box.
- Multi-page TIFF, image-list inputs (from a file or buffered/streamed stdin via
  `stream_filelist`), `tessedit_page_number` single-page selection and
  `page_separator`; every renderer appends one document and PDF is a single
  multi-page file.
- User dictionaries (`--user-words`, `--user-patterns`), character
  whitelists/blacklists, thresholding methods and the layout-analysis
  parameters.

On the committed test corpus the output is byte-identical to the reference:
the wide audit (four fixtures × every PSM × every renderer) compares 416
outputs with zero differences. The remaining recorded differences are faithful
host/library differences (there is no open port divergence); see
[docs/known-deviations.md](docs/known-deviations.md).

Not implemented yet:

- The legacy recognition engine (OEM 0). The main engine is LSTM-only;
  M6 adds an OSD-only legacy static classifier (`osd.traineddata`), so the
  port no longer mirrors the C++ `DISABLED_LEGACY_ENGINE` configuration,
  where OSD is disabled entirely.
- crates.io publication and binary releases: the release pipeline is wired —
  pushing a `v*` tag runs the full quality gates, attaches the CLI binaries
  (x86_64 GNU/musl-static, aarch64 musl-static, x86_64 Windows GNU, with
  sha256) to the tag as Tangled artifacts downloadable from the repository's
  tags page, and then publishes `tesseract-core` followed by `tesseract-cli`
  to crates.io (`.tangled/workflows/release.yml`). The first release needs
  the maintainer to add the `CARGO_REGISTRY_TOKEN` and
  `RELEASE_APP_PASSWORD` repository secrets (the owner DID arrives from CI
  as `TANGLED_REPO_DID`; `RELEASE_HANDLE` is only an optional override)
  and push the version tag; see
  [docs/research-and-plan.md §7.2](docs/research-and-plan.md).

The milestone plan and investigation notes are in
[docs/research-and-plan.md](docs/research-and-plan.md) (Chinese).

## Quick start

```sh
cargo build --release
cargo test --workspace

# recognize a line image (needs a .traineddata file)
cargo run -p tesseract-cli -- photo.png stdout --psm 7 -l eng --tessdata-dir /path/to/tessdata
# → The quick brown fox jumps over the lazy dog.
```

As a library:

```rust
use tesseract_core::api::Tesseract;

let model = std::fs::read("eng.traineddata")?;
let image = std::fs::read("line.png")?;
let mut ocr = Tesseract::from_traineddata(&model)?;
let line = ocr.recognize_single_line_bytes(&image)?;
println!("{}", line.text);
```

The stable API is `tesseract_core::api`: `Tesseract` (text, layout and OSD
entry points), `OsdEngine`/`OsdPage`, `PageSegMode`, `LineResult`,
`RecognizedWord`, `LayoutInfo`/`LayoutAnalysis`, `RawPix`, the parameter
structs (`ThresholdParams`, `TextordParams`, `UserDictOptions`) and the
renderer support helpers. The six-level result model behind
`recognize_page_result*` and the ported internals are public only under the
default `internals` feature and hidden from the documentation; use
`default-features = false` to depend on the stable surface alone (a CI gate
builds and lints that configuration).

WebAssembly — the engine is wasm-safe (no C dependencies, no filesystem or
thread access in the core), and `crates/tesseract-wasm-demo` is a minimal
wasm-bindgen example that runs on the stable surface alone:

```sh
rustup target add wasm32-unknown-unknown
cargo build -p tesseract-core -p tesseract-wasm-demo --target wasm32-unknown-unknown

# end-to-end smoke test: build the demo, generate the JS bindings and run
# them under node against the committed oracle goldens (needs node and
# `cargo install wasm-bindgen-cli --version 0.2.130 --locked`)
bash tools/wasm-smoke.sh
```

## Development

```
crates/tesseract-core   the engine (mirrors the C++ source tree)
crates/tesseract-cli    the `tesseract` front-end and the output renderers
crates/tesseract-wasm-demo  minimal wasm-bindgen example (not published)
tools/                  oracle build, golden generation, audits, local CI
tests/golden/           reference outputs committed from the oracle
tesseract/              vendored C++ reference (gitignored, never compiled)
```

- Dependencies are pure Rust: [`image`](https://crates.io/crates/image) for
  decoding and [`flate2`](https://crates.io/crates/flate2) (`rust_backend`)
  for PDF deflate. No `*-sys` crates and no C compilation anywhere in the
  tree — the wasm build gate would catch them.
- Tests diff against committed oracle outputs, so `cargo test --workspace`
  needs no C++ toolchain. Tests that load a model at runtime read
  `.oracle/tessdata/` and skip cleanly when it is absent; CI downloads the
  two pinned models listed in `tools/tessdata.sha256`.
- [tools/README.md](tools/README.md) documents the oracle and audit scripts,
  [AGENTS.md](AGENTS.md) collects the porting and testing conventions, and
  `.tangled/workflows/ci.yml` lists the gates (fmt, `clippy -D warnings`,
  tests incl. the `simd` feature, the stable surface without `internals`,
  documentation build, wasm build + node smoke test, parameter audit).

## License

Apache-2.0, matching upstream Tesseract. This is a port of the Apache-licensed
Tesseract sources — each module cites the files it derives from — not of its
binaries.
