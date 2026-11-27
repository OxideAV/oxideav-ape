//! Multichannel, 32-bit and large-frame interoperability, pinned
//! without external tools.
//!
//! Two kinds of pin:
//!
//! * **Vendor streams decode.** The `tests/fixtures/` files listed in
//!   [`VENDOR`] were produced by the vendor console tool (v13.22) as a
//!   black box — `mac <name>.wav <name>.ape -c<level>`, then
//!   `mac <name>.ape -v` and a `mac <name>.ape out.wav -d` round trip
//!   that returned the source WAV byte for byte. The sources are
//!   deterministic: one draw `r = s >> 8` of the generator
//!   `s <- (s * 1103515245 + 12345) mod 2^31` per sample, in
//!   interleaved order from the listed seed, with
//!   `full = 2^(bits-1) - 1`. `tone` is
//!   `trunc(0.4 * full * sin(i * (0.05 + 0.013 * c)))` plus
//!   `(r mod 201 - 100) * max(1, full >> 14)` for block `i` of channel
//!   `c` (8-bit values wrap into a byte); `noise` is
//!   `(r mod (2 * full + 2)) - full - 1`; `spike_after_silence` is
//!   digital silence with one sample of 1234 fifty blocks before the
//!   end. Each test checks the decode against the MD5 of that source
//!   PCM; every frame's stored CRC is verified on the way.
//! * **Our streams are the ones the vendor tool accepted.** [`PINNED`]
//!   fixes the MD5 of this crate's encoder output for generated inputs
//!   of each shape. Those exact files were verified (`-v`) and decoded
//!   (`-d`, byte-identical WAV) by the vendor tool when the digests
//!   were recorded; set `APE_PIN_DUMP=<dir>` to write them out and
//!   repeat the measurement.

use oxideav_ape::md5::Md5;
use oxideav_ape::{ApeDecoder, CompressionLevel, EncoderConfig, Error, FileInfo, encode_pcm};

fn hex(digest: [u8; 16]) -> String {
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

macro_rules! fixture {
    ($name:literal) => {
        (
            $name,
            include_bytes!(concat!("fixtures/", $name, ".ape")).as_slice(),
        )
    };
}

/// `(fixture, channels, bits, blocks, level, source PCM MD5)`.
type VendorRow = (
    (&'static str, &'static [u8]),
    u16,
    u16,
    u64,
    u16,
    &'static str,
);

const VENDOR: &[VendorRow] = &[
    (
        fixture!("mc3_16b_c1000"),
        3,
        16,
        300,
        1000,
        "85d675fc80dd745731bfeb995ce97826",
    ),
    (
        fixture!("mc4_16b_c2000"),
        4,
        16,
        300,
        2000,
        "2b2eab62fc1b623f0b87ec16bf9649ef",
    ),
    (
        fixture!("mc5_24b_c1000"),
        5,
        24,
        300,
        1000,
        "46638b0d659b59df3857c0400889370c",
    ),
    (
        fixture!("mc6_24b_c3000"),
        6,
        24,
        300,
        3000,
        "cfe33fae55e0f9feec2b2626579dd660",
    ),
    (
        fixture!("mc8_16b_c1000"),
        8,
        16,
        300,
        1000,
        "940095f292618273efb59350b123f9d7",
    ),
    (
        fixture!("mc9_16b_c4000"),
        9,
        16,
        300,
        4000,
        "5f470f99a44bcdcaf6f5a9296c9740f9",
    ),
    (
        fixture!("mc32_16b_c1000"),
        32,
        16,
        100,
        1000,
        "afdf0a9aa3e2bbfac47abeb79e827689",
    ),
    (
        fixture!("mc6_8b_c2000"),
        6,
        8,
        300,
        2000,
        "d7fa0b279212a0b61b52bb771c4759ff",
    ),
    (
        fixture!("mc7_8b_c1000"),
        7,
        8,
        300,
        1000,
        "8b00145206cf5d34ec84b4bc68b014c5",
    ),
    (
        fixture!("mc4_32b_c2000"),
        4,
        32,
        300,
        2000,
        "ec5283d7bfc58213f910d448f477169b",
    ),
    (
        fixture!("mc7_32b_c1000"),
        7,
        32,
        200,
        1000,
        "182c4101c25a091c5e33f2c6cce834ff",
    ),
    (
        fixture!("s32_mono_noise_c1000"),
        1,
        32,
        400,
        1000,
        "b524cd8612facb43a698e89c015551f1",
    ),
    (
        fixture!("s32_stereo_noise_c2000"),
        2,
        32,
        400,
        2000,
        "5b032ac0c4b74e07f50a110193e238e7",
    ),
    (
        fixture!("s32_stereo_noise_c4000"),
        2,
        32,
        400,
        4000,
        "f615cffdc08666ad3fc0ee598156ddab",
    ),
    (
        fixture!("s32_stereo_tone_c5000"),
        2,
        32,
        600,
        5000,
        "e555c419c9e4936e57ffd71bff265a2e",
    ),
    (
        fixture!("big_frame_mono8k_c5000"),
        1,
        16,
        1_179_748,
        5000,
        "34d364e8003dd9cf1ec065471d57a526",
    ),
];

#[test]
fn vendor_multichannel_and_32_bit_streams_decode_exactly() {
    for &((name, data), channels, bits, blocks, level, md5) in VENDOR {
        let dec = ApeDecoder::new(data).unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = dec.info();
        assert_eq!(info.version, 3990, "{name}");
        assert_eq!(info.channels, channels, "{name}");
        assert_eq!(info.bits_per_sample, bits, "{name}");
        assert_eq!(info.compression_level.as_u16(), level, "{name}");
        assert_eq!(info.total_blocks(), blocks, "{name}");
        // decode_all_bytes verifies every frame's stored CRC.
        let pcm = dec
            .decode_all_bytes()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(pcm.len() as u64, info.pcm_bytes().unwrap(), "{name}");
        assert_eq!(hex(Md5::digest(&pcm)), md5, "{name}");
    }
}

#[test]
fn level_5000_frame_size_is_accepted() {
    // The vendor tool writes 1179648-block frames at level 5000: one
    // full (silent) frame, then a 100-block frame holding the spike.
    let (_, data) = fixture!("big_frame_mono8k_c5000");
    let dec = ApeDecoder::new(data).unwrap();
    let info = dec.info();
    assert_eq!(info.blocks_per_frame, 1_179_648);
    assert_eq!(info.total_frames, 2);
    assert_eq!(info.final_frame_blocks, 100);
    let last = dec.decode_frame_pcm(1).unwrap();
    assert_eq!(last[0][50], 1234);
    assert_eq!(last[0].iter().filter(|&&v| v != 0).count(), 1);
    assert_eq!(info.locate_block(1_179_648 + 50), Some((1, 50)));
    assert_eq!(info.duration_micros(), Some(147_468_500));
}

#[test]
fn vendor_streams_re_encode_to_the_same_pcm_at_every_level() {
    // Decode each vendor stream, encode the PCM with this crate at all
    // five levels, decode again: the shape survives the loop exactly.
    for &((name, data), channels, bits, _, _, md5) in VENDOR {
        if name.starts_with("big_frame") {
            continue; // 2.3 MB of PCM five times over: covered below
        }
        let dec = ApeDecoder::new(data).unwrap();
        let rate = dec.info().sample_rate;
        let mut per_channel = vec![Vec::new(); usize::from(channels)];
        for f in 0..dec.frame_count() {
            for (dst, src) in per_channel.iter_mut().zip(dec.decode_frame_pcm(f).unwrap()) {
                dst.extend(src);
            }
        }
        for level in CompressionLevel::ALL {
            let cfg = EncoderConfig::new(level, channels, rate, bits);
            let file = encode_pcm(cfg, &per_channel).unwrap_or_else(|e| panic!("{name}: {e}"));
            let again = ApeDecoder::new(&file).unwrap().decode_all_bytes().unwrap();
            assert_eq!(hex(Md5::digest(&again)), md5, "{name} at {level}");
        }
    }
}

/// The generator the fixture recipes use.
struct Lcg(u64);

impl Lcg {
    fn draw(&mut self) -> i64 {
        self.0 = (self.0 * 1_103_515_245 + 12_345) % (1 << 31);
        (self.0 >> 8) as i64
    }
}

#[derive(Clone, Copy)]
enum Signal {
    /// Full-scale uniform noise on every channel.
    Noise,
    /// A triangle wave per channel plus low-level noise.
    Tone,
    /// Channel 0 silent, the others noise at one eighth of full scale.
    FirstSilent,
}

fn generate(channels: u16, bits: u16, blocks: usize, signal: Signal, seed: u64) -> Vec<Vec<i32>> {
    let mut lcg = Lcg(seed);
    let full = (1i64 << (bits - 1)) - 1;
    let mut out = vec![Vec::with_capacity(blocks); usize::from(channels)];
    for i in 0..blocks {
        for (c, ch) in out.iter_mut().enumerate() {
            let r = lcg.draw();
            let v = match signal {
                Signal::Noise => r % (2 * full + 2) - full - 1,
                Signal::Tone => {
                    // Integer triangle wave (period 60 + 7c blocks,
                    // amplitude 0.4 full scale) — no floating point,
                    // so the input is identical on every platform.
                    let period = 60 + 7 * c as i64;
                    let amp = full * 2 / 5;
                    let pos = i as i64 % period;
                    let tri = (4 * amp * pos / period - 2 * amp).abs() - amp;
                    tri + (r % 201 - 100) * (full >> 14).max(1)
                }
                Signal::FirstSilent => {
                    if c == 0 {
                        0
                    } else {
                        (r % (2 * full + 2) - full - 1) / 8
                    }
                }
            };
            ch.push(v.clamp(-full - 1, full) as i32);
        }
    }
    out
}

/// The canonical WAV this crate's encoder stores for a generated
/// input (what the vendor tool's decode writes back).
fn canonical_wav(channels: u16, rate: u32, bits: u16, pcm: &[u8]) -> Vec<u8> {
    let mut w = oxideav_ape::canonical_wav_header(channels, rate, bits, pcm.len() as u32);
    w.extend_from_slice(pcm);
    w
}

/// `(name, channels, bits, blocks, signal, seed, level, blocks per
/// frame, MD5 of the encoded file)`.
type PinRow = (
    &'static str,
    u16,
    u16,
    usize,
    Signal,
    u64,
    u16,
    u32,
    &'static str,
);

const PINNED: &[PinRow] = &[
    (
        "pin_mono_16b_c2000",
        1,
        16,
        3000,
        Signal::Tone,
        11,
        2000,
        73728,
        "8ba9610f0aa341c7cbbec26ecd2d0733",
    ),
    (
        "pin_stereo_16b_c3000",
        2,
        16,
        3000,
        Signal::Tone,
        12,
        3000,
        73728,
        "79a1d342e5a7ba351e93ddc7ef734bbf",
    ),
    (
        "pin_stereo_24b_c4000",
        2,
        24,
        3000,
        Signal::Noise,
        13,
        4000,
        73728,
        "d3ec360b77a8425975cfffa65e192508",
    ),
    (
        "pin_stereo_8b_c5000",
        2,
        8,
        3000,
        Signal::Tone,
        14,
        5000,
        73728,
        "89582a44b7f0254972275f84e6e544ee",
    ),
    (
        "pin_multiframe_16b_c1000",
        2,
        16,
        5000,
        Signal::Tone,
        15,
        1000,
        2048,
        "66fa8e15c9a0028f9bf219d9c9714fcf",
    ),
    (
        "pin_4ch_16b_c2000",
        4,
        16,
        1500,
        Signal::Tone,
        16,
        2000,
        73728,
        "9e5e870ad8b271a02cbcfd4e5982aa30",
    ),
    (
        "pin_6ch_24b_c3000",
        6,
        24,
        1500,
        Signal::Tone,
        17,
        3000,
        73728,
        "8ed65e135f3588395da79fddb69cf3dc",
    ),
    (
        "pin_8ch_16b_c4000",
        8,
        16,
        1500,
        Signal::Noise,
        18,
        4000,
        73728,
        "a4e43d5f68e29e0c23df74ba8c881f7d",
    ),
    (
        "pin_5ch_16b_c1000",
        5,
        16,
        1500,
        Signal::Tone,
        19,
        1000,
        73728,
        "7d2aef0f28398e763706878054ec6b82",
    ),
    (
        "pin_6ch_8b_c2000",
        6,
        8,
        1500,
        Signal::Tone,
        20,
        2000,
        73728,
        "8f7ea501cd46f70a89bfaeea357b66e7",
    ),
    (
        "pin_7ch_32b_c1000",
        7,
        32,
        1000,
        Signal::Tone,
        21,
        1000,
        73728,
        "334176e065efbd84fff120e5772ca2b7",
    ),
    (
        "pin_32ch_16b_c1000",
        32,
        16,
        300,
        Signal::Tone,
        22,
        1000,
        73728,
        "984ba18135dbb5acfd8313d3629cc4b9",
    ),
    (
        "pin_mono_32b_c1000",
        1,
        32,
        3000,
        Signal::Noise,
        23,
        1000,
        73728,
        "5e0500c28447a68300161b9097f43f7b",
    ),
    (
        "pin_stereo_32b_c2000",
        2,
        32,
        3000,
        Signal::Noise,
        24,
        2000,
        73728,
        "b60a938c5357b824ad34cd2d3993f9d6",
    ),
    (
        "pin_stereo_32b_c5000",
        2,
        32,
        3000,
        Signal::Tone,
        25,
        5000,
        73728,
        "be0247b2e7a2ef4a963d5a6a99156c35",
    ),
    // Long and loud enough that the 32-bit adaptive-filter weights
    // leave the 16-bit range partway through the frame.
    (
        "pin_loud_32b_c2000",
        2,
        32,
        22050,
        Signal::FirstSilent,
        26,
        2000,
        73728,
        "0e15035f87540cf9e28434f276bc3137",
    ),
];

#[test]
fn encoder_output_matches_the_vendor_verified_streams() {
    let dump = std::env::var_os("APE_PIN_DUMP").map(std::path::PathBuf::from);
    let mut mismatches = Vec::new();
    for &(name, channels, bits, blocks, signal, seed, level, per_frame, md5) in PINNED {
        let pcm = generate(channels, bits, blocks, signal, seed);
        let level = CompressionLevel::from_u16(level).unwrap();
        let cfg = EncoderConfig::new(level, channels, 44100, bits).with_blocks_per_frame(per_frame);
        let file = encode_pcm(cfg, &pcm).unwrap_or_else(|e| panic!("{name}: {e}"));
        // Whatever the digest, the stream must decode back exactly.
        let dec = ApeDecoder::new(&file).unwrap();
        let bytes = dec
            .decode_all_bytes()
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let expected = oxideav_ape::interleave_pcm_bytes(&pcm, bits).unwrap();
        assert_eq!(bytes, expected, "{name}: self round trip");
        if let Some(dir) = &dump {
            std::fs::write(dir.join(format!("{name}.ape")), &file).unwrap();
            std::fs::write(
                dir.join(format!("{name}.wav")),
                canonical_wav(channels, 44100, bits, &expected),
            )
            .unwrap();
        }
        let got = hex(Md5::digest(&file));
        if got != md5 {
            mismatches.push(format!("{name}: {got}"));
        }
    }
    assert!(
        mismatches.is_empty(),
        "encoder output changed (re-verify against the vendor tool before re-pinning):\n{}",
        mismatches.join("\n")
    );
}

#[test]
fn unsupported_shapes_are_typed_errors() {
    // Seven channels at 16 / 24 bits: the vendor tool does not decode
    // its own output for this shape, so there is nothing to match.
    for bits in [16u16, 24] {
        let cfg = EncoderConfig::new(CompressionLevel::Fast, 7, 48000, bits);
        assert!(matches!(
            encode_pcm(cfg, &vec![vec![0i32; 8]; 7]),
            Err(Error::InvalidInput(_))
        ));
    }
    let cfg = EncoderConfig::new(CompressionLevel::Fast, 33, 48000, 16);
    assert!(matches!(
        encode_pcm(cfg, &vec![vec![0i32; 8]; 33]),
        Err(Error::InvalidInput(_))
    ));
    // A 32-bit stream has no 32-bit residual view.
    let (_, data) = fixture!("s32_mono_noise_c1000");
    let dec = ApeDecoder::new(data).unwrap();
    assert!(matches!(dec.frame_residuals(0), Err(Error::Unsupported(_))));
    assert!(dec.decode_frame_pcm(0).is_ok());
}

#[test]
fn junk_prefix_trailing_bytes_and_cut_files() {
    let (_, data) = fixture!("mc4_16b_c2000");
    let reference = ApeDecoder::new(data).unwrap().decode_all_bytes().unwrap();

    // A junk prefix of every alignment (the seek table keeps counting
    // from the magic; the bit array's word grid moves with the data).
    for junk in [1usize, 2, 3, 4, 129, 1000] {
        let mut file = vec![0x55u8; junk];
        file.extend_from_slice(data);
        let dec = ApeDecoder::new(&file).unwrap();
        assert_eq!(dec.info().junk_bytes, junk);
        assert_eq!(dec.decode_all_bytes().unwrap(), reference, "junk {junk}");
        // The same file with the table rewritten as buffer offsets.
        let info = FileInfo::parse(&file).unwrap();
        let table_at = junk + 52 + 24;
        for (i, entry) in info.seek_table.iter().enumerate() {
            let at = table_at + i * 4;
            file[at..at + 4].copy_from_slice(&(entry + junk as u32).to_le_bytes());
        }
        assert_eq!(
            ApeDecoder::new(&file).unwrap().decode_all_bytes().unwrap(),
            reference,
            "junk {junk}, buffer-relative table"
        );
    }

    // Bytes after the payload (a trailing tag block) are not audio.
    let mut tagged = data.to_vec();
    tagged.extend_from_slice(&[0xA7u8; 160]);
    assert_eq!(
        ApeDecoder::new(&tagged)
            .unwrap()
            .decode_all_bytes()
            .unwrap(),
        reference
    );

    // A file cut inside its only frame: a clean error at every length
    // short of the final pad, never a panic and never wrong PCM.
    let audio_start = FileInfo::parse(data).unwrap().audio_data_offset;
    for cut in (0..data.len()).step_by(7) {
        match ApeDecoder::new(&data[..cut]) {
            Ok(dec) => {
                assert!(cut >= audio_start);
                // Only the trailing pad may be missing without the
                // frame CRC noticing.
                if let Ok(pcm) = dec.decode_all_bytes() {
                    assert_eq!(pcm, reference, "cut at {cut}");
                    assert!(cut + 8 >= data.len(), "cut at {cut}");
                }
            }
            Err(Error::Truncated | Error::InvalidMagic) => assert!(cut < audio_start),
            Err(e) => panic!("cut at {cut}: {e}"),
        }
    }

    // A multi-frame file cut after its first frame still yields that
    // frame.
    let two = include_bytes!("fixtures/two_frame_mono8k.ape");
    let info = FileInfo::parse(two).unwrap();
    let (_, first_end) = info.frame_byte_range(0).unwrap();
    // Keep the first frame plus the word its coder reads ahead into.
    let keep = (first_end as usize + 8).min(two.len() - 1);
    let dec = ApeDecoder::new(&two[..keep]).unwrap();
    assert_eq!(
        dec.decode_frame_bytes(0).unwrap(),
        ApeDecoder::new(two).unwrap().decode_frame_bytes(0).unwrap()
    );
    assert!(dec.decode_frame_bytes(1).is_err());
}

#[test]
fn output_limits_bound_what_a_small_file_can_demand() {
    use oxideav_ape::file_header::MAX_BLOCKS_PER_FRAME;
    // Forty frames of flagged silence, then the header rewritten to
    // claim the largest frame size: under 1 KiB asking for 377 MiB.
    let cfg = EncoderConfig::new(CompressionLevel::Fast, 2, 44100, 16).with_blocks_per_frame(16);
    let mut file = encode_pcm(cfg, &[vec![0i32; 640], vec![0i32; 640]]).unwrap();
    assert!(file.len() < 1024);
    file[52 + 4..52 + 8].copy_from_slice(&MAX_BLOCKS_PER_FRAME.to_le_bytes());
    file[52 + 8..52 + 12].copy_from_slice(&MAX_BLOCKS_PER_FRAME.to_le_bytes());
    let dec = ApeDecoder::new(&file).unwrap();
    assert_eq!(dec.frame_count(), 40);
    assert_eq!(
        dec.info().pcm_bytes(),
        Some(40 * u64::from(MAX_BLOCKS_PER_FRAME) * 4)
    );
    // The whole-stream call refuses before allocating anything.
    assert!(matches!(
        dec.decode_all_bytes(),
        Err(Error::LimitExceeded(_))
    ));
    // One frame (9 MiB) fits the default limit; its CRC then exposes
    // the rewritten header.
    assert!(matches!(
        dec.decode_frame_bytes(0),
        Err(Error::Malformed(_))
    ));
    // A caller-set limit applies per frame too.
    let tight = ApeDecoder::new(&file).unwrap().with_output_limit(1 << 20);
    assert_eq!(tight.output_limit(), 1 << 20);
    assert!(matches!(
        tight.decode_frame_bytes(0),
        Err(Error::LimitExceeded(_))
    ));
    assert!(matches!(
        tight.decode_frame_pcm(0),
        Err(Error::LimitExceeded(_))
    ));
    // A real stream of long silence passes once the limit is lifted
    // (and is refused, typed, under a limit below its size).
    let (_, big) = fixture!("big_frame_mono8k_c5000");
    let dec = ApeDecoder::new(big).unwrap();
    assert_eq!(dec.decode_all_bytes().unwrap().len(), 1_179_748 * 2);
    assert!(matches!(
        ApeDecoder::new(big)
            .unwrap()
            .with_output_limit(1 << 20)
            .decode_all_bytes(),
        Err(Error::LimitExceeded(_))
    ));
}
