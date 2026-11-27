//! Frame PCM reconstruction — the staged
//! `docs/audio/ape/format-reference.md` §6.1 per-block call order over
//! the [`crate::predict::ArrayPredictor`] chains, the §6.9 channel
//! decorrelation (orientation, sign, and truncating division), and the
//! §6.9 per-bit-depth sample reassembly.
//!
//! For a `>= 3950` stereo frame the coded arrays arrive Y first
//! (difference-type), X second (average-type), and the per-block order
//! is:
//!
//! ```text
//! Y = predictor_Y.decode(nY, lastX)   # cross term: previous block's X
//! X = predictor_X.decode(nX, Y)       # cross term: this block's Y
//! lastX = X
//! s0 = X - (Y / 2)                    # truncating division (§6.9)
//! s1 = s0 + Y
//! ```
//!
//! `s0` is the **first** stored sample of the interleaved pair (WAV
//! channel 0). For 3930–3949 files the coded order is X first, Y
//! second, and no cross term exists (§6.1/§6.2). Mono uses X alone; a
//! pseudo-stereo frame decodes the single shared array as X, treats
//! `Y = 0`, and emits it on both channels; a fully-silent frame is
//! handled upstream (it carries no entropy payload at all).

use crate::error::{Error, Result};
use crate::frame::{FrameFlags, FrameResiduals, WideFrameResiduals};
use crate::header::CompressionLevel;
use crate::predict::{ArrayPredictor, CROSS_TERM_VERSION, WideArrayPredictor};

/// §6.9 channel decorrelation, decode direction: recover the stored
/// sample pair `(s0, s1)` from the decorrelated `(X, Y)` pair. The
/// `/ 2` is a truncating integer division — substituting an arithmetic
/// shift is observably wrong on odd negative `Y` (§6.12).
#[inline]
pub const fn reconstruct_sample_pair(x: i32, y: i32) -> (i32, i32) {
    let s0 = x.wrapping_sub(y / 2);
    (s0, s0.wrapping_add(y))
}

/// The channel pairs a stream of three or more channels decorrelates,
/// as the index of each pair's first channel.
///
/// Black-box (vendor streams of every channel count from 3 to 32 at
/// each bit depth, with distinct content per channel; frame CRCs and
/// the source PCM as the fitness test): a multichannel frame codes one
/// array per channel, each through its own mono-form predictor chain
/// with no cross term. At 16 and 24 bits, for the pairs below, array
/// `i` carries the average-type signal `X` and array `i + 1` the
/// difference-type signal `Y` of the §6.9 transform over channels `i`
/// and `i + 1`: four channels pair `(0,1)` and `(2,3)`; six pair
/// `(0,1)` and `(4,5)`; eight and more pair `(0,1)`, `(4,5)` and
/// `(6,7)`; three and five pair nothing. At 8 and 32 bits no channel
/// is paired at any count. Seven channels at 16 / 24 bits return
/// `None`: the vendor tool does not decode its own output for that
/// shape, so it has no reference.
pub(crate) fn multichannel_pairs(
    channels: usize,
    bits_per_sample: u16,
) -> Option<&'static [usize]> {
    if !matches!(bits_per_sample, 16 | 24) {
        return Some(&[]);
    }
    match channels {
        4 => Some(&[0, 2]),
        6 => Some(&[0, 4]),
        7 => None,
        8..=32 => Some(&[0, 4, 6]),
        _ => Some(&[]),
    }
}

/// Undo the pair transform of [`multichannel_pairs`] in place over
/// per-channel signals.
fn multichannel_reconstruct(signals: &mut [Vec<i32>], bits_per_sample: u16) -> Result<()> {
    // A shape with no reference layout is left unpaired; the decoder
    // facade accepts such a frame only when its stored CRC agrees.
    let pairs = multichannel_pairs(signals.len(), bits_per_sample).unwrap_or(&[]);
    for &first in pairs {
        let (head, tail) = signals.split_at_mut(first + 1);
        for (x, y) in head[first].iter_mut().zip(tail[0].iter_mut()) {
            let (s0, s1) = reconstruct_sample_pair(*x, *y);
            *x = s0;
            *y = s1;
        }
    }
    Ok(())
}

/// Apply the pair transform of [`multichannel_pairs`]: per-channel PCM
/// in, the signals each array codes out.
fn multichannel_decorrelate(channels: &[Vec<i32>], bits_per_sample: u16) -> Result<Vec<Vec<i32>>> {
    let pairs = multichannel_pairs(channels.len(), bits_per_sample).ok_or(Error::InvalidInput(
        "seven-channel streams at 16 or 24 bits are not supported",
    ))?;
    if channels.iter().any(|c| c.len() != channels[0].len()) {
        return Err(Error::Malformed("PCM channels disagree on length"));
    }
    let mut signals = channels.to_vec();
    for &first in pairs {
        let (head, tail) = signals.split_at_mut(first + 1);
        for (s0, s1) in head[first].iter_mut().zip(tail[0].iter_mut()) {
            let y = s1.wrapping_sub(*s0);
            *s0 = s0.wrapping_add(y / 2);
            *s1 = y;
        }
    }
    Ok(signals)
}

/// Reconstruct one non-silent frame's per-channel PCM from its decoded
/// residual arrays. `version` / `level` / `channels` come from the
/// parsed file header. Returns one array per PCM channel.
///
/// Fully-silent frames never reach this function (their
/// [`FrameResiduals::silent`] arrays already are the PCM); files below
/// version 3930 surface [`Error::NotImplemented`] (§6.2 — outside the
/// staged predictor material).
pub fn frame_pcm(
    res: &FrameResiduals,
    version: u16,
    level: CompressionLevel,
    channels: u16,
) -> Result<Vec<Vec<i32>>> {
    frame_pcm_at_depth(res, version, level, channels, 16)
}

/// [`frame_pcm`] with the stream's bit depth, which selects the
/// channel pairing of a stream of three or more channels
/// ([`multichannel_pairs`]); mono and stereo do not depend on it.
pub(crate) fn frame_pcm_at_depth(
    res: &FrameResiduals,
    version: u16,
    level: CompressionLevel,
    channels: u16,
    bits_per_sample: u16,
) -> Result<Vec<Vec<i32>>> {
    if res.silent {
        return Ok(res.arrays.clone());
    }
    let flags = res.prologue.flags.unwrap_or_default();
    match (channels, res.arrays.len()) {
        (1, 1) => {
            // Mono: X alone, cross term 0 (§6.1).
            let mut x_pred = ArrayPredictor::new(version, level)?;
            Ok(vec![
                res.arrays[0].iter().map(|&r| x_pred.decode(r, 0)).collect(),
            ])
        }
        (2, 1) if flags.has(FrameFlags::PSEUDO_STEREO) => {
            // Pseudo-stereo: decode X only, Y = 0 collapses the §6.9
            // equations so both output channels equal X.
            let mut x_pred = ArrayPredictor::new(version, level)?;
            let x: Vec<i32> = res.arrays[0].iter().map(|&r| x_pred.decode(r, 0)).collect();
            Ok(vec![x.clone(), x])
        }
        (2, 2) => {
            let n = res.arrays[0].len();
            if res.arrays[1].len() != n {
                return Err(Error::Malformed("stereo coded arrays disagree on length"));
            }
            let mut ch0 = Vec::with_capacity(n);
            let mut ch1 = Vec::with_capacity(n);
            if version >= CROSS_TERM_VERSION {
                // §6.1: Y coded first, X second; Y's cross term is the
                // previous block's X (0 at frame start), X's is this
                // block's Y.
                let (arr_y, arr_x) = (&res.arrays[0], &res.arrays[1]);
                let mut y_pred = ArrayPredictor::new(version, level)?;
                let mut x_pred = ArrayPredictor::new(version, level)?;
                let mut last_x = 0i32;
                for i in 0..n {
                    let y = y_pred.decode(arr_y[i], last_x);
                    let x = x_pred.decode(arr_x[i], y);
                    last_x = x;
                    let (s0, s1) = reconstruct_sample_pair(x, y);
                    ch0.push(s0);
                    ch1.push(s1);
                }
            } else {
                // §6.1: below 3950 the order inverts — X first, Y
                // second — and there is no cross term at all.
                let (arr_x, arr_y) = (&res.arrays[0], &res.arrays[1]);
                let mut x_pred = ArrayPredictor::new(version, level)?;
                let mut y_pred = ArrayPredictor::new(version, level)?;
                for i in 0..n {
                    let x = x_pred.decode(arr_x[i], 0);
                    let y = y_pred.decode(arr_y[i], 0);
                    let (s0, s1) = reconstruct_sample_pair(x, y);
                    ch0.push(s0);
                    ch1.push(s1);
                }
            }
            Ok(vec![ch0, ch1])
        }
        (c, n) if c >= 3 && n == usize::from(c) => {
            // Three or more channels: every array runs its own
            // mono-form chain, then the paired channels are
            // reconstructed (see `multichannel_pairs`).
            let mut signals = res
                .arrays
                .iter()
                .map(|arr| {
                    let mut pred = ArrayPredictor::new(version, level)?;
                    Ok(arr.iter().map(|&r| pred.decode(r, 0)).collect())
                })
                .collect::<Result<Vec<Vec<i32>>>>()?;
            multichannel_reconstruct(&mut signals, bits_per_sample)?;
            Ok(signals)
        }
        _ => Err(Error::Malformed(
            "channel count disagrees with the coded array layout",
        )),
    }
}

/// [`frame_pcm`] for a 32-bit-sample stream: the same per-block walk
/// over [`WideArrayPredictor`] chains. Each reconstructed signal value
/// leaves its chain as the low 32 bits of the 64-bit result, the
/// stereo cross terms are those 32-bit values, and the §6.9
/// decorrelation wraps in 32 bits (black-box: full-scale 32-bit stereo
/// streams, whose `s1 - s0` passes 32 bits on most blocks, decode with
/// every frame CRC agreeing).
pub(crate) fn frame_pcm_wide(
    res: &WideFrameResiduals,
    version: u16,
    level: CompressionLevel,
    channels: u16,
) -> Result<Vec<Vec<i32>>> {
    let silent_pcm = |n: usize| vec![vec![0i32; n]; usize::from(channels)];
    if res.silent {
        return Ok(silent_pcm(res.arrays.first().map_or(0, Vec::len)));
    }
    let flags = res.prologue.flags.unwrap_or_default();
    let mono = |arr: &Vec<i64>| -> Result<Vec<i32>> {
        let mut pred = WideArrayPredictor::new(version, level)?;
        Ok(arr.iter().map(|&r| pred.decode(r, 0) as i32).collect())
    };
    match (channels, res.arrays.len()) {
        (1, 1) => Ok(vec![mono(&res.arrays[0])?]),
        (2, 1) if flags.has(FrameFlags::PSEUDO_STEREO) => {
            let x = mono(&res.arrays[0])?;
            Ok(vec![x.clone(), x])
        }
        (2, 2) => {
            let (arr_y, arr_x) = (&res.arrays[0], &res.arrays[1]);
            let n = arr_y.len();
            if arr_x.len() != n {
                return Err(Error::Malformed("stereo coded arrays disagree on length"));
            }
            let mut y_pred = WideArrayPredictor::new(version, level)?;
            let mut x_pred = WideArrayPredictor::new(version, level)?;
            let mut ch0 = Vec::with_capacity(n);
            let mut ch1 = Vec::with_capacity(n);
            let mut last_x = 0i32;
            for i in 0..n {
                let y = y_pred.decode(arr_y[i], i64::from(last_x)) as i32;
                let x = x_pred.decode(arr_x[i], i64::from(y)) as i32;
                last_x = x;
                let (s0, s1) = reconstruct_sample_pair(x, y);
                ch0.push(s0);
                ch1.push(s1);
            }
            Ok(vec![ch0, ch1])
        }
        (c, n) if c >= 3 && n == usize::from(c) => {
            let mut signals = res
                .arrays
                .iter()
                .map(mono)
                .collect::<Result<Vec<Vec<i32>>>>()?;
            multichannel_reconstruct(&mut signals, 32)?;
            Ok(signals)
        }
        _ => Err(Error::Malformed(
            "channel count disagrees with the coded array layout",
        )),
    }
}

/// Encode mirror of [`frame_pcm_wide`]: per-channel 32-bit PCM in,
/// 64-bit coded residual arrays out (Y then X for stereo, one array
/// per channel otherwise). The decorrelated pair is formed in wrapping
/// 32-bit arithmetic, which is what the decode direction inverts.
pub(crate) fn pcm_to_coded_arrays_wide(
    channels: &[Vec<i32>],
    version: u16,
    level: CompressionLevel,
) -> Result<Vec<Vec<i64>>> {
    match channels {
        [ch0, ch1] => {
            if ch0.len() != ch1.len() {
                return Err(Error::Malformed("PCM channels disagree on length"));
            }
            let mut x_pred = WideArrayPredictor::new(version, level)?;
            let mut y_pred = WideArrayPredictor::new(version, level)?;
            let n = ch0.len();
            let mut arr_y = Vec::with_capacity(n);
            let mut arr_x = Vec::with_capacity(n);
            let mut last_x = 0i32;
            for i in 0..n {
                let y = ch1[i].wrapping_sub(ch0[i]);
                let x = ch0[i].wrapping_add(y / 2);
                arr_y.push(y_pred.encode(i64::from(y), i64::from(last_x)));
                arr_x.push(x_pred.encode(i64::from(x), i64::from(y)));
                last_x = x;
            }
            Ok(vec![arr_y, arr_x])
        }
        [] => Err(Error::Malformed("no PCM channels to encode")),
        [mono] => {
            let mut pred = WideArrayPredictor::new(version, level)?;
            Ok(vec![
                mono.iter().map(|&s| pred.encode(i64::from(s), 0)).collect(),
            ])
        }
        many => multichannel_decorrelate(many, 32)?
            .iter()
            .map(|ch| {
                let mut pred = WideArrayPredictor::new(version, level)?;
                Ok(ch.iter().map(|&s| pred.encode(i64::from(s), 0)).collect())
            })
            .collect(),
    }
}

/// Crate-derived encode mirror of [`frame_pcm`] for the mono and
/// plain-stereo shapes: per-channel PCM in, coded residual arrays out
/// (in stream order — Y then X for `>= 3950` stereo, X then Y below,
/// per §6.1), with predictor state trajectories identical to the
/// decode direction's. The staged reference pins only the decode
/// direction; this inverse exists to round-trip-validate the branches
/// no vendor fixture reaches (§6.13).
pub fn pcm_to_coded_arrays(
    channels: &[Vec<i32>],
    version: u16,
    level: CompressionLevel,
) -> Result<Vec<Vec<i32>>> {
    pcm_to_coded_arrays_at_depth(channels, version, level, 16)
}

/// [`pcm_to_coded_arrays`] with the stream's bit depth (see
/// [`frame_pcm_at_depth`]).
pub(crate) fn pcm_to_coded_arrays_at_depth(
    channels: &[Vec<i32>],
    version: u16,
    level: CompressionLevel,
    bits_per_sample: u16,
) -> Result<Vec<Vec<i32>>> {
    match channels {
        [mono] => {
            let mut x_pred = ArrayPredictor::new(version, level)?;
            Ok(vec![mono.iter().map(|&x| x_pred.encode(x, 0)).collect()])
        }
        [ch0, ch1] => {
            if ch0.len() != ch1.len() {
                return Err(Error::Malformed("PCM channels disagree on length"));
            }
            let mut x_pred = ArrayPredictor::new(version, level)?;
            let mut y_pred = ArrayPredictor::new(version, level)?;
            let n = ch0.len();
            let mut arr_first = Vec::with_capacity(n);
            let mut arr_second = Vec::with_capacity(n);
            let mut last_x = 0i32;
            for i in 0..n {
                // §6.9 encode direction: Y = s1 - s0; X = s0 + Y/2.
                let y = ch1[i].wrapping_sub(ch0[i]);
                let x = ch0[i].wrapping_add(y / 2);
                if version >= CROSS_TERM_VERSION {
                    arr_first.push(y_pred.encode(y, last_x));
                    arr_second.push(x_pred.encode(x, y));
                    last_x = x;
                } else {
                    arr_first.push(x_pred.encode(x, 0));
                    arr_second.push(y_pred.encode(y, 0));
                }
            }
            Ok(vec![arr_first, arr_second])
        }
        [] => Err(Error::Malformed("no PCM channels to encode")),
        many => {
            // Three or more channels: one mono-form array per channel
            // over the pair-decorrelated signals (see `frame_pcm`).
            multichannel_decorrelate(many, bits_per_sample)?
                .iter()
                .map(|ch| {
                    let mut pred = ArrayPredictor::new(version, level)?;
                    Ok(ch.iter().map(|&x| pred.encode(x, 0)).collect())
                })
                .collect()
        }
    }
}

/// Assemble per-channel PCM into the stored interleaved byte order
/// (the byte stream the per-frame CRC covers and a WAV `data` chunk
/// carries), per the §6.9 bit-depth table: 8-bit stores `value + 128`
/// as one unsigned byte, 16-bit one little-endian `i16`, 24-bit three
/// little-endian bytes (two's-complement truncation), 32-bit one
/// little-endian `i32` (the layout a 32-bit integer WAV carries;
/// black-box — the vendor tool's 32-bit output and the stored frame
/// CRCs agree with it).
pub fn interleave_pcm_bytes(channels: &[Vec<i32>], bits_per_sample: u16) -> Result<Vec<u8>> {
    let n = channels.first().map_or(0, Vec::len);
    if channels.iter().any(|c| c.len() != n) {
        return Err(Error::Malformed("PCM channels disagree on length"));
    }
    let bytes_per = match bits_per_sample {
        8 => 1usize,
        16 => 2,
        24 => 3,
        32 => 4,
        _ => {
            return Err(Error::Malformed("bits per sample outside {8, 16, 24, 32}"));
        }
    };
    let align = channels.len() * bytes_per;
    let mut out = vec![0u8; n * align];
    if align == 0 {
        return Ok(out);
    }
    // One pass per channel, writing its bytes at their place in every
    // sample frame.
    for (c, ch) in channels.iter().enumerate() {
        let at = c * bytes_per;
        let frames = out.chunks_exact_mut(align).zip(ch);
        match bits_per_sample {
            8 => frames.for_each(|(f, &v)| f[at] = v.wrapping_add(128) as u8),
            16 => {
                frames.for_each(|(f, &v)| f[at..at + 2].copy_from_slice(&(v as i16).to_le_bytes()))
            }
            24 => frames.for_each(|(f, &v)| f[at..at + 3].copy_from_slice(&v.to_le_bytes()[..3])),
            _ => frames.for_each(|(f, &v)| f[at..at + 4].copy_from_slice(&v.to_le_bytes())),
        }
    }
    Ok(out)
}

/// Inverse of [`interleave_pcm_bytes`]: split stored interleaved PCM
/// bytes into per-channel sample arrays per the §6.9 bit-depth table
/// (8-bit unbiased by 128, 16-bit little-endian `i16`, 24-bit three
/// little-endian bytes sign-extended). The buffer must hold a whole
/// number of sample frames.
pub fn deinterleave_pcm_bytes(
    bytes: &[u8],
    bits_per_sample: u16,
    channels: u16,
) -> Result<Vec<Vec<i32>>> {
    let bytes_per = match bits_per_sample {
        8 => 1usize,
        16 => 2,
        24 => 3,
        32 => 4,
        _ => {
            return Err(Error::InvalidInput(
                "bits per sample outside {8, 16, 24, 32}",
            ));
        }
    };
    if channels == 0 {
        return Err(Error::InvalidInput("channel count must be non-zero"));
    }
    let align = bytes_per * usize::from(channels);
    if !bytes.len().is_multiple_of(align) {
        return Err(Error::InvalidInput(
            "PCM byte buffer is not a whole number of sample frames",
        ));
    }
    let n = bytes.len() / align;
    let mut out = vec![Vec::with_capacity(n); usize::from(channels)];
    for frame in bytes.chunks_exact(align) {
        for (ch, s) in frame.chunks_exact(bytes_per).enumerate() {
            let v = match bits_per_sample {
                8 => i32::from(s[0]) - 128,
                16 => i32::from(i16::from_le_bytes([s[0], s[1]])),
                24 => (i32::from_le_bytes([0, s[0], s[1], s[2]])) >> 8,
                _ => i32::from_le_bytes([s[0], s[1], s[2], s[3]]),
            };
            out[ch].push(v);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::FramePrologue;

    #[test]
    fn deinterleave_inverts_interleave_at_every_depth() {
        let cases: [(u16, i32); 3] = [(8, 127), (16, 32767), (24, 8_388_607)];
        for (bits, max) in cases {
            let ch0: Vec<i32> = vec![0, 1, -1, max, -max - 1, max / 3, -max / 7];
            let ch1: Vec<i32> = ch0.iter().map(|v| -v / 2).collect();
            let bytes = interleave_pcm_bytes(&[ch0.clone(), ch1.clone()], bits).unwrap();
            assert_eq!(
                deinterleave_pcm_bytes(&bytes, bits, 2).unwrap(),
                vec![ch0.clone(), ch1],
                "{bits}-bit stereo"
            );
            let mono = interleave_pcm_bytes(std::slice::from_ref(&ch0), bits).unwrap();
            assert_eq!(deinterleave_pcm_bytes(&mono, bits, 1).unwrap(), vec![ch0]);
        }
        assert!(deinterleave_pcm_bytes(&[0; 3], 16, 1).is_err());
        assert!(deinterleave_pcm_bytes(&[0; 4], 20, 1).is_err());
        let wide = [i32::MIN, -1, 0, 1, i32::MAX];
        let bytes = interleave_pcm_bytes(&[wide.to_vec()], 32).unwrap();
        assert_eq!(bytes.len(), 20);
        assert_eq!(&bytes[..4], &i32::MIN.to_le_bytes());
        assert_eq!(
            deinterleave_pcm_bytes(&bytes, 32, 1).unwrap(),
            vec![wide.to_vec()]
        );
        assert!(deinterleave_pcm_bytes(&[0; 4], 16, 0).is_err());
        assert_eq!(
            deinterleave_pcm_bytes(&[], 16, 2).unwrap(),
            vec![Vec::<i32>::new(), Vec::new()]
        );
    }

    fn residuals(arrays: Vec<Vec<i32>>, flags: Option<u32>) -> FrameResiduals {
        FrameResiduals {
            prologue: FramePrologue {
                crc31: 0,
                flags: flags.map(FrameFlags),
                len: if flags.is_some() { 8 } else { 4 },
            },
            arrays,
            end_bit_pos: 0,
            silent: false,
        }
    }

    #[test]
    fn reconstruct_pair_uses_truncating_division() {
        // Odd negative Y: -3 / 2 == -1 under truncation (an arithmetic
        // shift would give -2, which §6.12 pins as observably wrong).
        assert_eq!(reconstruct_sample_pair(10, -3), (11, 8));
        assert_eq!(reconstruct_sample_pair(10, 3), (9, 12));
        assert_eq!(reconstruct_sample_pair(0, 0), (0, 0));
    }

    #[test]
    fn reconstruct_inverts_the_pinned_encoder_form() {
        // §6.9 encode: Y = s1 - s0; X = s0 + Y/2. Round-trip a signed
        // grid including odd differences of both signs.
        for s0 in -5i32..=5 {
            for s1 in -5i32..=5 {
                let y = s1 - s0;
                let x = s0 + y / 2;
                assert_eq!(reconstruct_sample_pair(x, y), (s0, s1), "s0={s0} s1={s1}");
            }
        }
    }

    #[test]
    fn mono_first_sample_identity() {
        let res = residuals(vec![vec![1234, 0, 0, 0]], None);
        let pcm = frame_pcm(&res, 3990, CompressionLevel::Fast, 1).unwrap();
        assert_eq!(pcm.len(), 1);
        assert_eq!(pcm[0][0], 1234);
    }

    #[test]
    fn pseudo_stereo_duplicates_x_on_both_channels() {
        let res = residuals(vec![vec![5, -3, 8]], Some(FrameFlags::PSEUDO_STEREO));
        let pcm = frame_pcm(&res, 3990, CompressionLevel::Normal, 2).unwrap();
        assert_eq!(pcm.len(), 2);
        assert_eq!(pcm[0], pcm[1]);
    }

    #[test]
    fn stereo_zero_arrays_stay_zero() {
        let res = residuals(vec![vec![0; 32], vec![0; 32]], None);
        for version in [3930u16, 3949, 3950, 3990] {
            let pcm = frame_pcm(&res, version, CompressionLevel::Fast, 2).unwrap();
            assert!(pcm.iter().all(|c| c.iter().all(|&v| v == 0)));
        }
    }

    #[test]
    fn layout_mismatches_are_rejected() {
        let res = residuals(vec![vec![0; 4], vec![0; 5]], None);
        assert!(matches!(
            frame_pcm(&res, 3990, CompressionLevel::Fast, 2),
            Err(Error::Malformed(_))
        ));
        let res = residuals(vec![vec![0; 4]], None);
        assert!(matches!(
            frame_pcm(&res, 3990, CompressionLevel::Fast, 2),
            Err(Error::Malformed(_))
        ));
        let res = residuals(vec![vec![0; 4], vec![0; 4]], None);
        assert!(matches!(
            frame_pcm(&res, 3990, CompressionLevel::Fast, 1),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn unpinned_versions_surface_not_implemented() {
        let res = residuals(vec![vec![0; 4]], None);
        assert!(matches!(
            frame_pcm(&res, 3920, CompressionLevel::Fast, 1),
            Err(Error::NotImplemented)
        ));
    }

    /// Deterministic pseudo-noise for round-trip sweeps.
    fn noise(seed: u64, len: usize, bound: i32) -> Vec<i32> {
        let mut s = seed;
        (0..len)
            .map(|_| {
                s ^= s << 13;
                s ^= s >> 7;
                s ^= s << 17;
                ((s >> 33) as i32) % (2 * bound) - bound
            })
            .collect()
    }

    #[test]
    fn pcm_round_trips_through_the_encode_mirror_every_form_and_level() {
        // Every (version-form, level) pair the staged material covers,
        // mono and stereo, including all the branches no vendor
        // fixture reaches: the 3930 single-arm form, the era-B delta
        // rule (3950 with level < 5000), the level-5000 era quirk, and
        // the multi-stage cascade orderings.
        let versions_levels: &[(u16, &[CompressionLevel])] = &[
            (
                3930,
                &[
                    CompressionLevel::Fast,
                    CompressionLevel::Normal,
                    CompressionLevel::High,
                    CompressionLevel::ExtraHigh,
                ],
            ),
            (
                3949,
                &[CompressionLevel::Normal, CompressionLevel::ExtraHigh],
            ),
            (3950, &CompressionLevel::ALL[..]),
            (3979, &CompressionLevel::ALL[..]),
            (3990, &CompressionLevel::ALL[..]),
        ];
        for &(version, levels) in versions_levels {
            for &level in levels {
                // Mono.
                let mono = vec![noise(version as u64, 700, 20000)];
                let coded = pcm_to_coded_arrays(&mono, version, level).unwrap();
                let res = residuals(coded, None);
                let back = frame_pcm(&res, version, level, 1).unwrap();
                assert_eq!(back, mono, "mono v{version} {level:?}");
                // Stereo (correlated channels, so X/Y are both active).
                let ch0 = noise(version as u64 ^ 7, 700, 20000);
                let ch1: Vec<i32> = ch0
                    .iter()
                    .zip(noise(version as u64 ^ 9, 700, 3000))
                    .map(|(&a, b)| a + b)
                    .collect();
                let stereo = vec![ch0, ch1];
                let coded = pcm_to_coded_arrays(&stereo, version, level).unwrap();
                let res = residuals(coded, None);
                let back = frame_pcm(&res, version, level, 2).unwrap();
                assert_eq!(back, stereo, "stereo v{version} {level:?}");
            }
        }
    }

    #[test]
    fn interleave_16_bit_is_le_sample_pairs() {
        let bytes = interleave_pcm_bytes(&[vec![1, -2], vec![0x0100, -1]], 16).unwrap();
        assert_eq!(bytes, [0x01, 0x00, 0x00, 0x01, 0xFE, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn interleave_8_bit_biases_by_128() {
        let bytes = interleave_pcm_bytes(&[vec![0, -128, 127]], 8).unwrap();
        assert_eq!(bytes, [128, 0, 255]);
    }

    #[test]
    fn interleave_24_bit_truncates_two_complement() {
        let bytes = interleave_pcm_bytes(&[vec![1, -1, -8_388_608]], 24).unwrap();
        assert_eq!(bytes, [1, 0, 0, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x80]);
    }

    #[test]
    fn interleave_rejects_ragged_and_unstaged_depths() {
        assert!(interleave_pcm_bytes(&[vec![0; 2], vec![0; 3]], 16).is_err());
        assert!(interleave_pcm_bytes(&[vec![0; 2]], 12).is_err());
        assert_eq!(interleave_pcm_bytes(&[], 16).unwrap(), Vec::<u8>::new());
    }
}
