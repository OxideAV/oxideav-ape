#![no_main]
//! A structurally valid stream with mutated contents. The first input
//! bytes choose the stream shape and seed a small PCM signal; this
//! crate's encoder turns that into a real file; the remaining input
//! bytes are then XOR-ed into the frame payload (or, on request, into
//! the header fields). The decoder must fail cleanly or decode — and
//! an unmutated stream must decode to the PCM it was made from.

use libfuzzer_sys::fuzz_target;
use oxideav_ape::{ApeDecoder, CompressionLevel, EncoderConfig, FileInfo, encode_pcm};

fuzz_target!(|data: &[u8]| {
    let [shape, geometry, seed_a, seed_b, where_, rest @ ..] = data else {
        return;
    };
    let level = CompressionLevel::ALL[usize::from(shape % 5)];
    let bits = [8u16, 16, 24, 32][usize::from((shape / 5) % 4)];
    // Mono and stereo dominate; the multichannel layouts get a share.
    let channels = match (shape / 20) % 12 {
        0..=3 => 1u16,
        4..=7 => 2,
        8 => 3,
        9 => 4,
        10 => 6,
        _ => 8,
    };
    let blocks = 16 + usize::from(*geometry) * 3;
    let per_frame = [64u32, 200, 1024][usize::from(geometry % 3)];

    // A deterministic signal: per-channel ramp plus noise, scaled to
    // the depth (full scale every fourth seed, to reach the wide coder
    // branches).
    let full = (1i64 << (bits - 1)) - 1;
    let amp = if seed_a % 4 == 0 { full } else { full >> 3 };
    let mut state = u64::from(*seed_a) << 8 | u64::from(*seed_b) | 1 << 20;
    let pcm: Vec<Vec<i32>> = (0..channels)
        .map(|c| {
            (0..blocks)
                .map(|i| {
                    state = (state * 1_103_515_245 + 12_345) % (1 << 31);
                    let ramp = (i as i64 * (31 + i64::from(c) * 7)) % (amp + 1);
                    let noise = (state >> 8) as i64 % (amp / 4 + 1);
                    (ramp - amp / 2 + noise).clamp(-full - 1, full) as i32
                })
                .collect()
        })
        .collect();
    let cfg = EncoderConfig::new(level, channels, 44100, bits).with_blocks_per_frame(per_frame);
    let mut file = encode_pcm(cfg, &pcm).expect("a valid shape encodes");
    let info = FileInfo::parse(&file).expect("our own stream parses");
    let expected = oxideav_ape::interleave_pcm_bytes(&pcm, bits).unwrap();

    if rest.is_empty() {
        // Unmutated: exact round trip.
        let got = ApeDecoder::new(&file).unwrap().decode_all_bytes().unwrap();
        assert_eq!(got, expected);
        return;
    }

    // Mutate the frame payload (default) or the header region.
    let (lo, hi) = if where_ % 8 == 0 {
        (0, info.audio_data_offset)
    } else {
        (info.audio_data_offset, file.len())
    };
    let span = hi - lo;
    let start = lo + usize::from(*where_) * 13 % span.max(1);
    for (i, b) in rest.iter().enumerate() {
        let at = lo + (start - lo + i * (1 + usize::from(where_ % 5))) % span.max(1);
        if at < file.len() {
            file[at] ^= b;
        }
    }

    let Ok(dec) = ApeDecoder::new(&file) else {
        return;
    };
    let dec = dec.with_output_limit(8 << 20);
    for index in 0..dec.frame_count().min(8) {
        let _ = dec.decode_frame_pcm(index);
        if let Ok(bytes) = dec.decode_frame_bytes(index) {
            // A payload mutation that still passes the frame CRC of an
            // unchanged header decoded to the original audio.
            if where_ % 8 != 0 && dec.info().blocks_per_frame == per_frame {
                let align = expected.len() / blocks.max(1);
                let from = index as usize * per_frame as usize * align;
                if let Some(want) = expected.get(from..from + bytes.len()) {
                    // CRC-31 collisions are possible in principle; a
                    // mismatch here would be a 2^-31 event per case.
                    assert_eq!(bytes, want);
                }
            }
        }
    }
    let _ = dec.decode_all_bytes();
});
