//! Text-format clustering helpers used by normproto
//! (`classify/clusttool.cpp:112-243`, `classify/cluster.h`).
//!
//! The integer matcher never clusters at runtime; it only reads the prototypes
//! a training run wrote. This is the reading half.
//!
//! SPDX-License-Identifier: Apache-2.0
//! Derived from Tesseract (Google), licensed under Apache-2.0.

use crate::ccutil::serialis::{SerialError, TFile};

/// `PARAM_DESC` (classify/ocrfeatures.h): one feature dimension.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ParamDesc {
    pub circular: bool,
    pub non_essential: bool,
    pub min: f32,
    pub max: f32,
    pub range: f32,
    pub half_range: f32,
    pub mid_range: f32,
}

/// `PROTOSTYLE` (cluster.h:48).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ProtoStyle {
    Spherical,
    #[default]
    Elliptical,
    Mixed,
    Automatic,
}

/// `PROTOTYPE` (cluster.h:67), restricted to what norm matching reads.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Prototype {
    pub significant: bool,
    pub merged: bool,
    pub style: ProtoStyle,
    pub num_samples: u32,
    pub mean: Vec<f32>,
    pub total_magnitude: f32,
    pub log_magnitude: f32,
    /// `Variance`/`Magnitude`/`Weight` union: spherical uses one value,
    /// elliptical one per dimension.
    pub variance: Vec<f32>,
    pub magnitude: Vec<f32>,
    pub weight: Vec<f32>,
}

/// `ReadSampleSize` (clusttool.cpp:112): one integer in `0..=65535`.
pub fn read_sample_size(fp: &mut TFile) -> Result<u16, SerialError> {
    let line = fp.fgets(100).ok_or(SerialError::UnexpectedEof)?;
    let text = String::from_utf8_lossy(&line);
    text.split_whitespace()
        .next()
        .and_then(|w| w.parse::<u16>().ok())
        .ok_or(SerialError::BadLength)
}

/// `ReadNFloats` (clusttool.cpp:40): one line holding `n` C-locale floats.
fn read_n_floats(fp: &mut TFile, n: usize) -> Result<Vec<f32>, SerialError> {
    let line = fp.fgets(1024).ok_or(SerialError::UnexpectedEof)?;
    let text = String::from_utf8_lossy(&line);
    let mut out = Vec::with_capacity(n);
    for token in text.split_whitespace().take(n) {
        match token.parse::<f32>() {
            Ok(v) => out.push(v),
            Err(_) => return Err(SerialError::BadLength),
        }
    }
    if out.len() != n {
        return Err(SerialError::BadLength);
    }
    Ok(out)
}

/// `ReadParamDesc` (clusttool.cpp:139).
pub fn read_param_desc(fp: &mut TFile, n: usize) -> Result<Vec<ParamDesc>, SerialError> {
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let line = fp.fgets(320).ok_or(SerialError::UnexpectedEof)?;
        let text = String::from_utf8_lossy(&line);
        let mut tokens = text.split_whitespace();
        let linear = tokens.next().ok_or(SerialError::BadLength)?;
        let essential = tokens.next().ok_or(SerialError::BadLength)?;
        let min: f32 = tokens
            .next()
            .and_then(|t| t.parse().ok())
            .ok_or(SerialError::BadLength)?;
        let max: f32 = tokens
            .next()
            .and_then(|t| t.parse().ok())
            .ok_or(SerialError::BadLength)?;
        let range = max - min;
        out.push(ParamDesc {
            circular: linear.as_bytes().first() == Some(&b'c'),
            non_essential: essential.as_bytes().first() != Some(&b'e'),
            min,
            max,
            range,
            half_range: range / 2.0,
            mid_range: (max + min) / 2.0,
        });
    }
    Ok(out)
}

/// `ReadPrototype` (clusttool.cpp:168). `None` mirrors the C++ `nullptr` for
/// an unreadable prototype line.
pub fn read_prototype(fp: &mut TFile, n: usize) -> Result<Option<Prototype>, SerialError> {
    let line = match fp.fgets(320) {
        Some(l) => l,
        None => return Ok(None),
    };
    let text = String::from_utf8_lossy(&line);
    let mut tokens = text.split_whitespace();
    let (sig, shape, samples) = match (tokens.next(), tokens.next(), tokens.next()) {
        (Some(s), Some(sh), Some(c)) => (s, sh, c),
        _ => return Ok(None),
    };
    let num_samples: u32 = match samples.parse() {
        Ok(v) => v,
        Err(_) => return Ok(None),
    };
    let style = match shape.as_bytes().first() {
        Some(b's') => ProtoStyle::Spherical,
        Some(b'e') => ProtoStyle::Elliptical,
        Some(b'a') => ProtoStyle::Automatic,
        _ => ProtoStyle::Elliptical,
    };
    let mean = read_n_floats(fp, n)?;
    let mut proto = Prototype {
        significant: sig.as_bytes().first() == Some(&b's'),
        merged: false,
        style,
        num_samples,
        mean,
        total_magnitude: 1.0,
        log_magnitude: 0.0,
        variance: Vec::new(),
        magnitude: Vec::new(),
        weight: Vec::new(),
    };
    match style {
        ProtoStyle::Spherical => {
            let var = read_n_floats(fp, 1)?[0];
            proto.variance = vec![var];
            let mag = 1.0 / (2.0 * std::f64::consts::PI * f64::from(var)).sqrt();
            proto.magnitude = vec![mag as f32];
            proto.total_magnitude = mag.powi(n as i32) as f32;
            proto.log_magnitude = f64::from(proto.total_magnitude).ln() as f32;
            proto.weight = vec![1.0 / var];
        }
        ProtoStyle::Elliptical => {
            let var = read_n_floats(fp, n)?;
            proto.variance = var.clone();
            let mut magnitude = Vec::with_capacity(n);
            let mut weight = Vec::with_capacity(n);
            let mut total = 1.0f32;
            for v in &var {
                let m = 1.0f32 / (2.0f32 * std::f32::consts::PI * *v).sqrt();
                magnitude.push(m);
                weight.push(1.0f32 / *v);
                total *= m;
            }
            proto.magnitude = magnitude;
            proto.weight = weight;
            proto.total_magnitude = total;
            proto.log_magnitude = f64::from(total).ln() as f32;
        }
        _ => return Ok(None),
    }
    Ok(Some(proto))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_param_descs_like_cpp() {
        let mut f = TFile::open_bytes(
            b"4\nlinear   essential      -0.250000   0.750000\n\
              linear   non-essential   0.000000   1.000000\n\
              linear   non-essential   0.000000   1.000000\n\
              linear   non-essential   0.000000   1.000000\n"
                .to_vec(),
        );
        assert_eq!(read_sample_size(&mut f).unwrap(), 4);
        let d = read_param_desc(&mut f, 4).unwrap();
        assert_eq!(d.len(), 4);
        assert!(!d[0].circular);
        assert!(!d[0].non_essential);
        assert_eq!(d[0].range, 1.0);
        assert_eq!(d[0].half_range, 0.5);
        assert_eq!(d[0].mid_range, 0.25);
        assert!(d[1].non_essential);
    }

    #[test]
    fn reads_elliptical_prototype() {
        let mut f = TFile::open_bytes(
            b"significant   elliptical     1\n\t  0.370006  0.398652  0.176816  0.173388\n\t  0.000100  0.000100  0.000100  0.000100\n"
                .to_vec(),
        );
        let p = read_prototype(&mut f, 4).unwrap().unwrap();
        assert!(p.significant);
        assert_eq!(p.style, ProtoStyle::Elliptical);
        assert_eq!(p.num_samples, 1);
        assert_eq!(p.mean, vec![0.370006, 0.398652, 0.176816, 0.173388]);
        assert_eq!(p.weight[0], 10000.0);
    }
}
