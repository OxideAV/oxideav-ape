//! Vendor frame layout — the per-frame prologue, entropy-region
//! geometry, and channel interleaving that turn a seek-table frame
//! position into residual arrays.
//!
//! The staged `docs/audio/ape/format-reference.md` §4 marks the frame
//! boundary / bit-array priming and the per-frame running-state reset
//! as GAPs; every rule in this module was therefore established
//! **black-box**, by comparing this crate's §2-pinned coder against
//! frames produced by the vendor reference binary (v13.18 console
//! encoder, file version 3990) over engineered PCM inputs — silence
//! runs, zero-prefixed noise, single-sample spikes, equal-channel and
//! one-channel-silent stereo, and a two-frame file whose second frame
//! starts word-unaligned. No implementation source of any kind was
//! consulted. The empirical findings, each validated to bit-exact /
//! full-payload-consumption fitness:
//!
//! 1. **One bit array per file**: the whole audio-data region is a
//!    single bit array of 32-bit words **loaded little-endian** and
//!    consumed MSB-first (the §2.2 word indirection, with the word
//!    grid anchored at the audio-data start). Frame `i` begins at bit
//!    `(seek[i] - audio_start) * 8`; frame starts are byte-aligned but
//!    **not** word-aligned, so every multi-byte read goes through the
//!    bit array.
//! 2. **Prologue** (read as MSB-first 32-bit values *through the bit
//!    array*): one word whose bits 30..0 are `crc32(decoded frame PCM
//!    bytes) >> 1` (standard reflected CRC-32) and whose bit 31 marks
//!    that a second word of [`FrameFlags`] follows.
//! 3. **Frame flags**: bit 0 / bit 1 — a PCM channel is silent for
//!    the whole frame; bit 2 — the two stereo channels are identical
//!    ("pseudo-stereo"). A fully-silent frame carries no entropy
//!    payload at all; a pseudo-stereo frame carries **one** coded
//!    array; partial silence changes nothing about the layout.
//! 4. **Coder head**: one byte past the prologue is structural pad the
//!    coder never treats as payload ([`FRAME_PRIME_PAD_BYTES`]); the
//!    range decoder then primes per the staged-constants inference
//!    (first byte's top `EXTRA_BITS` bits).
//! 5. **Running-state init**: `KSum = 16384` per channel per frame
//!    ([`FRAME_KSUM_INIT`], pinned by matching the coded size of a
//!    4000-zero run to the byte). `k = 10` is the ladder position that
//!    `K_SUM_MIN_BOUNDARY` assigns to that `KSum` ([`FRAME_K_INIT`];
//!    the old-path `k` cannot be exercised against the current vendor
//!    encoder, which emits 3990-era streams only).
//! 6. **Stereo interleaving**: the two arrays are coded **per-sample
//!    interleaved** over one shared coder, with *independent*
//!    per-channel running states. (The wiki's "unpack array … then the
//!    second array" listing describes the logical result, not the
//!    physical symbol order.)
//!
//! What the arrays *are* (the decorrelated Y/X pair, difference-type
//! first for `>= 3950` — §6.1/§6.9) and how they become PCM (the §6
//! predictor chain + channel correlation) is implemented by
//! [`crate::predict`] and [`crate::pcm`]; this module stops at
//! residual arrays, plus exact PCM for the silence cases the flags
//! fully determine.

use crate::entropy::{EntropyInit, ResidualDecoder};
use crate::error::{Error, Result};
use crate::range_coder::{BitInput, RangeDecoder};

/// Per-frame, per-channel `KSum` init (empirical; see module docs).
pub const FRAME_KSUM_INIT: u32 = 16384;

/// Per-frame `k` init — the `K_SUM_MIN_BOUNDARY` ladder position of
/// [`FRAME_KSUM_INIT`] (`boundary[10] == 16384`). Consistent with the
/// ladder but not independently verifiable against the current vendor
/// encoder (new-path streams never read `k`).
pub const FRAME_K_INIT: u32 = 10;

/// Structural pad bytes between the prologue and the first coder
/// payload byte (empirical; see module docs).
pub const FRAME_PRIME_PAD_BYTES: usize = 1;

/// The caller-facing per-frame entropy init.
pub const FRAME_ENTROPY_INIT: EntropyInit = EntropyInit {
    k: FRAME_K_INIT,
    ksum: FRAME_KSUM_INIT,
};

/// Upper bound on a single frame's block count accepted by the frame
/// decoder — the header parser's own bound
/// ([`crate::file_header::MAX_BLOCKS_PER_FRAME`]). The largest value a
/// documented encoder profile writes is 1179648 (`73728 * 16`, level
/// 5000 — §1.4).
pub const MAX_FRAME_BLOCKS: u32 = crate::file_header::MAX_BLOCKS_PER_FRAME;

/// Zero-filled bytes the coder may read past the end of the audio
/// region before the frame is declared cut short. A complete stream's
/// final frame reads at most the coder's own lookahead (the 32-bit
/// register) past its last payload byte.
const MAX_OVERRUN_BYTES: u32 = 8;

/// Lookup tables for the reflected CRC-32 (polynomial `0xEDB88320`),
/// eight bytes per step: `CRC_TABLES[k][b]` is the CRC contribution of
/// byte `b` followed by `k` zero bytes. Built at compile time from the
/// polynomial alone.
static CRC_TABLES: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut b = 0;
    while b < 256 {
        let mut crc = b as u32;
        let mut bit = 0;
        while bit < 8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
            bit += 1;
        }
        tables[0][b] = crc;
        b += 1;
    }
    let mut k = 1;
    while k < 8 {
        let mut b = 0;
        while b < 256 {
            let prev = tables[k - 1][b];
            tables[k][b] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            b += 1;
        }
        k += 1;
    }
    tables
};

/// Standard reflected CRC-32 (polynomial `0xEDB88320`, init/xorout
/// `0xFFFF_FFFF`) — the checksum family the frame prologue stores over
/// the frame's decoded PCM bytes.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    let (chunks, tail) = data.as_chunks::<8>();
    for c in chunks {
        let lo = crc ^ u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        crc = CRC_TABLES[7][(lo & 0xFF) as usize]
            ^ CRC_TABLES[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC_TABLES[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC_TABLES[4][(lo >> 24) as usize]
            ^ CRC_TABLES[3][usize::from(c[4])]
            ^ CRC_TABLES[2][usize::from(c[5])]
            ^ CRC_TABLES[1][usize::from(c[6])]
            ^ CRC_TABLES[0][usize::from(c[7])];
    }
    for &b in tail {
        crc = (crc >> 8) ^ CRC_TABLES[0][((crc ^ u32::from(b)) & 0xFF) as usize];
    }
    !crc
}

/// Per-frame flags word (empirical; see module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct FrameFlags(pub u32);

impl FrameFlags {
    /// Bit 0 — a PCM channel is silent for the whole frame: the mono
    /// channel, or (empirically) the *second* stored stereo channel
    /// (the right channel of a WAV pair).
    pub const CH0_SILENT: u32 = 1;
    /// Bit 1 — the *first* stored stereo channel (the left channel of
    /// a WAV pair) is silent for the whole frame.
    pub const CH1_SILENT: u32 = 2;
    /// Bit 2 — the two stereo channels are identical; one array codes
    /// them both.
    pub const PSEUDO_STEREO: u32 = 4;

    /// Whether `bit` (one of the associated constants) is set.
    pub const fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }

    /// Whether every PCM channel of a `channels`-channel frame is
    /// flagged silent (such frames carry no entropy payload).
    pub const fn all_silent(self, channels: u16) -> bool {
        match channels {
            1 => self.has(Self::CH0_SILENT),
            2 => self.has(Self::CH0_SILENT) && self.has(Self::CH1_SILENT),
            _ => false,
        }
    }
}

/// Parsed frame prologue: the stored CRC field and optional flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramePrologue {
    /// Bits 30..0 of the stored first word: `crc32(frame PCM) >> 1`.
    pub crc31: u32,
    /// The flags word, present when bit 31 of the first word is set.
    pub flags: Option<FrameFlags>,
    /// Prologue size in bytes (4 or 8).
    pub len: usize,
}

impl FramePrologue {
    /// Read the prologue through the frame bit array (one or two
    /// MSB-first 32-bit reads).
    pub fn read(input: &mut BitInput<'_>) -> Self {
        let word0 = input.read_u32();
        if word0 & 0x8000_0000 != 0 {
            FramePrologue {
                crc31: word0 & 0x7FFF_FFFF,
                flags: Some(FrameFlags(input.read_u32())),
                len: 8,
            }
        } else {
            FramePrologue {
                crc31: word0,
                flags: None,
                len: 4,
            }
        }
    }

    /// Whether `pcm_bytes` (the frame's decoded PCM, in stored byte
    /// order) matches the stored checksum (`crc32(pcm) >> 1`).
    pub fn matches_pcm_crc(&self, pcm_bytes: &[u8]) -> bool {
        crc32(pcm_bytes) >> 1 == self.crc31
    }
}

/// One frame's entropy-layer decode result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameResiduals {
    /// The parsed prologue.
    pub prologue: FramePrologue,
    /// One residual array per **coded** array, in stream interleave
    /// order: `[mono]`, two arrays for plain stereo (empirically the
    /// difference-type array first, the mid-type second — the exact
    /// X/Y naming awaits the staged decorrelation orientation), or one
    /// shared array for pseudo-stereo.
    pub arrays: Vec<Vec<i32>>,
    /// Coder bit position after the last symbol, relative to the
    /// audio-data region (frame-payload accounting).
    pub end_bit_pos: u64,
    /// Whether the flags fully determine the frame's PCM (all-silent
    /// frames): every channel is zero for the whole frame.
    pub silent: bool,
}

/// One frame's entropy-layer result for a 32-bit-sample stream, whose
/// residuals span more than 32 bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WideFrameResiduals {
    pub(crate) prologue: FramePrologue,
    pub(crate) arrays: Vec<Vec<i64>>,
    pub(crate) silent: bool,
}

/// A frame opened up to its entropy payload: prologue parsed, block
/// count checked against the bytes present, coder not yet primed.
struct OpenFrame<'a> {
    prologue: FramePrologue,
    input: BitInput<'a>,
    /// Arrays the payload codes; `0` for a fully-silent frame.
    coded_arrays: usize,
    blocks: usize,
}

/// Parse a frame's prologue and decide its coded layout.
///
/// Layout by channel count: mono codes one array; stereo codes two
/// (one when the pseudo-stereo flag is set, none when both channels
/// are flagged silent); **three or more channels code one array per
/// channel**, interleaved per block like the stereo pair. The last
/// rule is black-box: vendor streams of 3 to 32 channels decode with
/// every frame CRC agreeing under it, and no such stream in the
/// measured set carries a flags word, so a flagged frame on more than
/// two channels is refused rather than guessed at.
fn open_frame(
    audio: &[u8],
    frame_byte_offset: usize,
    channels: u16,
    blocks: u32,
) -> Result<OpenFrame<'_>> {
    if channels == 0 || channels > crate::file_header::MAX_CHANNELS {
        return Err(Error::Malformed("channel count outside 1..=32"));
    }
    if blocks > MAX_FRAME_BLOCKS {
        return Err(Error::Malformed("frame block count exceeds the sane bound"));
    }
    // The first prologue word must lie inside the region.
    let available = audio
        .len()
        .checked_sub(frame_byte_offset)
        .filter(|&a| a >= 4)
        .ok_or(Error::Truncated)?;
    let mut input = BitInput::new_le_words(audio, (frame_byte_offset as u64) * 8);
    let prologue = FramePrologue::read(&mut input);
    let flags = prologue.flags.unwrap_or_default();
    let coded_arrays = match channels {
        1 | 2 if flags.all_silent(channels) => 0,
        1 => 1,
        2 if flags.has(FrameFlags::PSEUDO_STEREO) => 1,
        2 => 2,
        n if flags.0 != 0 => {
            let _ = n;
            return Err(Error::Unsupported(
                "frame flags on a stream of more than two channels",
            ));
        }
        n => usize::from(n),
    };
    let n = blocks as usize;
    // Every coded value narrows the coder interval by more than a
    // factor of two (the widest model symbol spans under half the
    // 65536 total — §2.5), so `n * coded_arrays` values need at least
    // that many payload bits. A header asking for more than the bytes
    // present can hold is refused before anything is sized by it.
    let needed_bits = (n as u64) * (coded_arrays as u64);
    if needed_bits > (available as u64).saturating_add(u64::from(MAX_OVERRUN_BYTES)) * 8 {
        return Err(Error::Truncated);
    }
    Ok(OpenFrame {
        prologue,
        input,
        coded_arrays,
        blocks: n,
    })
}

/// Run the entropy layer over an opened frame: `coded_arrays` arrays
/// interleaved per block over one coder, each with its own running
/// state (§4.4), every array starting from the §6.10.2 init.
fn decode_arrays<'a, T>(
    frame: OpenFrame<'a>,
    file_version: u16,
    mut next: impl FnMut(&mut ResidualDecoder<'a>) -> Result<T>,
) -> Result<(Vec<Vec<T>>, u64)> {
    let OpenFrame {
        mut input,
        coded_arrays,
        blocks: n,
        ..
    } = frame;
    // One structural pad byte, then the coder primes off the array.
    for _ in 0..FRAME_PRIME_PAD_BYTES {
        input.read_byte();
    }
    let rc = RangeDecoder::with_input(input);
    let mut dec = ResidualDecoder::with_coder(rc, file_version, FRAME_ENTROPY_INIT);
    let mut arrays: Vec<Vec<T>> = (0..coded_arrays).map(|_| Vec::with_capacity(n)).collect();
    if coded_arrays == 1 {
        for _ in 0..n {
            arrays[0].push(next(&mut dec)?);
        }
    } else {
        let mut states = vec![FRAME_ENTROPY_INIT; coded_arrays];
        for _ in 0..n {
            for (arr, state) in arrays.iter_mut().zip(states.iter_mut()) {
                dec.reset_state(*state);
                arr.push(next(&mut dec)?);
                *state = dec.running_state();
            }
        }
    }
    if dec.overrun_bytes() > MAX_OVERRUN_BYTES {
        return Err(Error::Truncated);
    }
    Ok((arrays, dec.bit_pos()))
}

/// The prologue of the frame at `frame_byte_offset` when its flags
/// mark every channel silent (mono, or both channels of a stereo
/// pair) — the frames that carry no entropy payload; `None` otherwise
/// (including when the frame does not lie inside `audio`).
pub(crate) fn silent_frame_prologue(
    audio: &[u8],
    frame_byte_offset: usize,
    channels: u16,
) -> Option<FramePrologue> {
    if audio.len().checked_sub(frame_byte_offset)? < 4 || !(1..=2).contains(&channels) {
        return None;
    }
    let mut input = BitInput::new_le_words(audio, (frame_byte_offset as u64) * 8);
    let prologue = FramePrologue::read(&mut input);
    prologue
        .flags
        .unwrap_or_default()
        .all_silent(channels)
        .then_some(prologue)
}

/// Decode one frame into its residual arrays.
///
/// `audio` is the **whole audio-data region** (the file from
/// [`crate::file_header::FileInfo::audio_data_offset`] to
/// [`crate::file_header::FileInfo::audio_data_end`]) — the bit array's
/// word grid is anchored at its start. `frame_byte_offset` is the
/// frame's byte offset within that region (`seek[i] - audio_start`);
/// `blocks` is the frame's audio block count
/// ([`crate::file_header::FileInfo::frame_blocks`]); `channels` is the
/// stream's channel count (1..=32).
pub fn decode_frame_residuals(
    audio: &[u8],
    frame_byte_offset: usize,
    file_version: u16,
    channels: u16,
    blocks: u32,
) -> Result<FrameResiduals> {
    let frame = open_frame(audio, frame_byte_offset, channels, blocks)?;
    let prologue = frame.prologue;
    // Fully-silent frames carry no entropy payload.
    if frame.coded_arrays == 0 {
        return Ok(FrameResiduals {
            prologue,
            arrays: vec![vec![0i32; frame.blocks]; usize::from(channels)],
            end_bit_pos: frame.input.bit_pos(),
            silent: true,
        });
    }
    let (arrays, end_bit_pos) = decode_arrays(frame, file_version, |d| d.decode_residual())?;
    Ok(FrameResiduals {
        prologue,
        arrays,
        end_bit_pos,
        silent: false,
    })
}

/// [`decode_frame_residuals`] for a 32-bit-sample stream.
pub(crate) fn decode_frame_residuals_wide(
    audio: &[u8],
    frame_byte_offset: usize,
    file_version: u16,
    channels: u16,
    blocks: u32,
) -> Result<WideFrameResiduals> {
    let frame = open_frame(audio, frame_byte_offset, channels, blocks)?;
    let prologue = frame.prologue;
    if frame.coded_arrays == 0 {
        return Ok(WideFrameResiduals {
            prologue,
            arrays: vec![vec![0i64; frame.blocks]; usize::from(channels)],
            silent: true,
        });
    }
    let (arrays, _) = decode_arrays(frame, file_version, |d| d.decode_residual_wide())?;
    Ok(WideFrameResiduals {
        prologue,
        arrays,
        silent: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_table_form_matches_the_bitwise_definition() {
        fn bitwise(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFFu32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
                }
            }
            !crc
        }
        let mut state = 0x1357_9BDFu32;
        let data: Vec<u8> = (0..1000)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 24) as u8
            })
            .collect();
        // Every length across several 8-byte steps, and every start
        // alignment.
        for len in 0..100 {
            assert_eq!(crc32(&data[..len]), bitwise(&data[..len]), "len {len}");
        }
        for start in 0..9 {
            assert_eq!(crc32(&data[start..]), bitwise(&data[start..]));
        }
    }

    #[test]
    fn crc32_matches_the_standard_vectors() {
        // The canonical IEEE CRC-32 check value.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn prologue_without_flag_bit_is_four_bytes() {
        // Word-aligned start: the bit-array 32-bit read equals the
        // little-endian load of the four raw bytes.
        let raw = [0x4D, 0x2B, 0x04, 0x71, 0xAA, 0xBB, 0xCC, 0xDD];
        let mut input = BitInput::new_le_words(&raw, 0);
        let p = FramePrologue::read(&mut input);
        assert_eq!(p.crc31, 0x7104_2B4D);
        assert_eq!(p.flags, None);
        assert_eq!(p.len, 4);
        assert_eq!(input.bit_pos(), 32);
    }

    #[test]
    fn prologue_with_flag_bit_reads_the_flags_word() {
        // First word with bit 31 set, then flags = 7.
        let raw = [0xBB, 0x36, 0x37, 0xAC, 0x07, 0x00, 0x00, 0x00];
        let mut input = BitInput::new_le_words(&raw, 0);
        let p = FramePrologue::read(&mut input);
        assert_eq!(p.crc31, 0x2C37_36BB);
        assert_eq!(p.flags, Some(FrameFlags(7)));
        assert_eq!(p.len, 8);
        assert_eq!(input.bit_pos(), 64);
    }

    #[test]
    fn prologue_reads_through_the_word_grid_when_unaligned() {
        // A frame starting at byte 1 of the audio region: the 32-bit
        // read must assemble across the LE-word grid, not from raw
        // sequential bytes. Grid words: LE(b3 b2 b1 b0), consumed
        // MSB-first — so bits 8..40 are b2 b1 b0 b7.
        let raw = [0xB0, 0xB1, 0x12, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7];
        let mut input = BitInput::new_le_words(&raw, 8);
        let p = FramePrologue::read(&mut input);
        assert_eq!(p.crc31, 0x12B1_B0B7);
        assert_eq!(p.flags, None);
        assert_eq!(p.len, 4);
    }

    #[test]
    fn all_silent_shapes() {
        assert!(FrameFlags(1).all_silent(1));
        assert!(!FrameFlags(0).all_silent(1));
        assert!(FrameFlags(3).all_silent(2));
        assert!(FrameFlags(7).all_silent(2));
        assert!(!FrameFlags(1).all_silent(2));
        assert!(!FrameFlags(2).all_silent(2));
        assert!(!FrameFlags(4).all_silent(2));
    }

    #[test]
    fn silent_frame_decodes_to_zero_arrays_without_entropy() {
        // A fully-silent stereo frame: prologue only, no payload.
        let audio = [0xBB, 0x36, 0x37, 0xAC, 0x07, 0x00, 0x00, 0x00];
        let out = decode_frame_residuals(&audio, 0, 3990, 2, 64).unwrap();
        assert!(out.silent);
        assert_eq!(out.end_bit_pos, 64);
        assert_eq!(out.arrays.len(), 2);
        assert!(
            out.arrays
                .iter()
                .all(|a| a.len() == 64 && a.iter().all(|&v| v == 0))
        );
    }

    #[test]
    fn crc_verify_accepts_matching_pcm() {
        // Stored word = crc32(pcm) >> 1 with bit 31 as the flag marker.
        let pcm = vec![0u8; 256];
        let p = FramePrologue {
            crc31: crc32(&pcm) >> 1,
            flags: Some(FrameFlags(3)),
            len: 8,
        };
        assert!(p.matches_pcm_crc(&pcm));
        assert!(!p.matches_pcm_crc(&[1, 2, 3]));
    }

    #[test]
    fn rejects_unstaged_channel_counts_and_truncation() {
        let audio = [0u8; 16];
        assert!(matches!(
            decode_frame_residuals(&audio, 0, 3990, 0, 4),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            decode_frame_residuals(&audio, 0, 3990, 33, 4),
            Err(Error::Malformed(_))
        ));
        // A flags word on more than two channels has no measured
        // meaning and is refused.
        let mut flagged = [0u8; 16];
        flagged[3] = 0x80; // bit 31 of the first word: flags follow
        flagged[4] = 0x01;
        assert!(matches!(
            decode_frame_residuals(&flagged, 0, 3990, 3, 4),
            Err(Error::Unsupported(_))
        ));
        // A block count the bytes present cannot hold.
        assert_eq!(
            decode_frame_residuals(&audio, 0, 3990, 2, 4096).unwrap_err(),
            Error::Truncated
        );
        assert_eq!(
            decode_frame_residuals(&audio, 14, 3990, 1, 4).unwrap_err(),
            Error::Truncated
        );
    }

    #[test]
    fn oversized_block_counts_are_rejected_before_allocation() {
        // A corrupted header must not drive a multi-gigabyte residual
        // allocation: the guard fires before any buffer is sized.
        let audio = [0u8; 16];
        assert!(matches!(
            decode_frame_residuals(&audio, 0, 3990, 1, MAX_FRAME_BLOCKS + 1),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            decode_frame_residuals(&audio, 0, 3990, 2, u32::MAX),
            Err(Error::Malformed(_))
        ));
        // Every documented blocks-per-frame value stays well inside.
        const { assert!(294912 < MAX_FRAME_BLOCKS) };
    }
}
