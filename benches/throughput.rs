//! Encode / decode throughput per compression level, in multiples of
//! real time.
//!
//! ```text
//! cargo bench --bench throughput            # all levels, 16- and 24-bit stereo
//! cargo bench --bench throughput -- 20      # seconds of audio per case (default 10)
//! ```
//!
//! The input is a synthetic music-like signal (a few detuned harmonic
//! voices with slow envelopes plus a noise floor, different per
//! channel) at 44.1 kHz stereo. Each case reports the best of three
//! runs. Output correctness is asserted: the decode must return the
//! input PCM.

use oxideav_ape::{ApeDecoder, CompressionLevel, EncoderConfig, encode_pcm};
use std::time::Instant;

const RATE: u32 = 44_100;

fn signal(bits: u16, seconds: u32) -> Vec<Vec<i32>> {
    let n = (RATE * seconds) as usize;
    let full = ((1i64 << (bits - 1)) - 1) as f64;
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    (0..2)
        .map(|c| {
            (0..n)
                .map(|i| {
                    let t = i as f64 / f64::from(RATE);
                    let mut v = 0.0;
                    for (k, (freq, amp)) in
                        [(196.0, 0.30), (293.7, 0.22), (440.0, 0.16), (1318.5, 0.08)]
                            .into_iter()
                            .enumerate()
                    {
                        let detune = 1.0 + 0.003 * (c as f64) * (k as f64 + 1.0);
                        let env = 0.55 + 0.45 * (t * (0.7 + 0.31 * k as f64)).sin();
                        v += amp * env * (std::f64::consts::TAU * freq * detune * t).sin();
                    }
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    let noise = ((state >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 0.01;
                    ((v + noise) * full * 0.9) as i32
                })
                .collect()
        })
        .collect()
}

fn best_of<T>(runs: u32, mut f: impl FnMut() -> T) -> (f64, T) {
    let mut best = f64::INFINITY;
    let mut out = None;
    for _ in 0..runs {
        let start = Instant::now();
        let value = f();
        best = best.min(start.elapsed().as_secs_f64());
        out = Some(value);
    }
    (best, out.expect("at least one run"))
}

fn main() {
    let seconds: u32 = std::env::args()
        .skip(1)
        .find_map(|a| a.parse().ok())
        .unwrap_or(10);
    println!("oxideav-ape throughput, {seconds} s of 44.1 kHz stereo per case (x real time)");
    println!(
        "{:<6} {:<6} {:>10} {:>10} {:>8}",
        "bits", "level", "encode", "decode", "ratio"
    );
    for bits in [16u16, 24] {
        let pcm = signal(bits, seconds);
        let raw = oxideav_ape::interleave_pcm_bytes(&pcm, bits).unwrap();
        for level in CompressionLevel::ALL {
            let cfg = EncoderConfig::new(level, 2, RATE, bits);
            let (enc_s, file) = best_of(3, || encode_pcm(cfg.clone(), &pcm).unwrap());
            let (dec_s, out) = best_of(3, || {
                ApeDecoder::new(&file)
                    .unwrap()
                    .with_output_limit(u64::MAX)
                    .decode_all_bytes()
                    .unwrap()
            });
            assert_eq!(out, raw, "{bits}-bit {level}");
            println!(
                "{:<6} {:<6} {:>9.1}x {:>9.1}x {:>7.1}%",
                bits,
                level.as_u16(),
                f64::from(seconds) / enc_s,
                f64::from(seconds) / dec_s,
                100.0 * file.len() as f64 / raw.len() as f64
            );
        }
    }
}
