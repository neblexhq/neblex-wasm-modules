//! Compare the ported `remove_enclosing_circle` against leptonica's own
//! output for the same 1-bpp image.
//!
//! Usage:
//!   cargo run -p tesseract-core --example probe_rmcircle -- in.raw out.raw
//!   cargo run -p tesseract-core --example probe_rmcircle -- in.png out.raw [dump_in.raw]
//!
//! For a `.png` input the port's own thresholder produces the binary, and
//! `dump_in.raw` writes that exact binary out so the C probe
//! (`tools/probe/rmandcircle.c`) can be run on the identical bytes — the two
//! cleaned outputs are then comparable pixel for pixel.
//!
//! The raw format is the codec-free one the C probe uses: `int32 width, int32
//! height`, then `height` rows of `width/32` `u32` words, MSB-first within a
//! word (leptonica's wpl packing).

use std::io::Write;
use tesseract_core::pix::binary::PixBinary;

fn read_raw(path: &str) -> PixBinary {
    let buf = std::fs::read(path).expect("read raw");
    let width = i32::from_le_bytes(buf[0..4].try_into().unwrap());
    let height = i32::from_le_bytes(buf[4..8].try_into().unwrap());
    let wpl = ((width + 31) / 32) as usize;
    let mut data = Vec::with_capacity(wpl * height as usize);
    for i in 0..wpl * height as usize {
        let off = 8 + i * 4;
        data.push(u32::from_le_bytes(buf[off..off + 4].try_into().unwrap()));
    }
    PixBinary {
        width,
        height,
        wpl,
        data,
    }
}

fn write_raw(path: &str, p: &PixBinary) {
    let mut out = std::fs::File::create(path).expect("create raw");
    out.write_all(&p.width.to_le_bytes()).unwrap();
    out.write_all(&p.height.to_le_bytes()).unwrap();
    for w in &p.data {
        out.write_all(&w.to_le_bytes()).unwrap();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        eprintln!("usage: {} in.raw|in.png out.raw [dump_in.raw]", args[0]);
        std::process::exit(2);
    }
    let input = &args[1];
    let pix = if input.ends_with(".png") {
        let bytes = std::fs::read(input).expect("read png");
        let raw = tesseract_core::api::Tesseract::decode_image(&bytes).expect("decode png");
        tesseract_core::ccmain::thresholder::threshold_to_pix(&raw)
    } else {
        read_raw(input)
    };
    if args.len() > 3 {
        write_raw(&args[3], &pix);
    }
    match PixBinary::remove_enclosing_circle(&pix) {
        None => {
            std::fs::File::create(&args[2])
                .expect("create out")
                .write_all(&(-1i32).to_le_bytes())
                .unwrap();
            println!("cleaned=NULL");
        }
        Some(p) => {
            write_raw(&args[2], &p);
            println!("cleaned {}x{} count={}", p.width, p.height, p.count_black());
        }
    }
}
