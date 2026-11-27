//! # oxideav-ape
//!
//! Clean-room **Monkey's Audio** (`.ape`) decoder and encoder: the
//! lossless codec by Matthew T. Ashland distributed at
//! <http://www.monkeysaudio.com/>, pairing channel decorrelation, a
//! cascade of adaptive predictors and a range-coded residual into an
//! exact integer-PCM round trip.
//!
//! * **Decode** ([`ApeDecoder`]): 3.99 files of 1 to 32 channels at 8,
//!   16, 24 and 32 bits and every compression level, each frame checked
//!   against its stored CRC. 3.93 – 3.98 files run the staged
//!   description of the older paths, which no genuine old stream has
//!   confirmed; older files parse but do not decode.
//! * **Encode** ([`ApeEncoder`], [`encode_pcm`], [`encode_wav`]):
//!   complete 3.99 files in the same shapes.
//! * **Hostile input**: [`FileInfo::parse`] validates every
//!   header-declared quantity, every accessor is total, and decoding is
//!   held to an output limit tied to the input length
//!   ([`ApeDecoder::with_output_limit`]).
//! * **Registry** (`registry` feature, on by default): codec `ape`
//!   plus a container with a seekable one-packet-per-frame demuxer
//!   (`registry`, `container`).
//!
//! The crate's README records what was measured against the vendor
//! tool and what is not supported. The rest of this page describes how
//! the layers were built up.
//!
//! Phase 1 ships **only** the 8-byte file-header prefix the staged
//! docs at `docs/audio/ape/wiki/Monkeys_Audio.wiki` pin:
//!
//! - 4-byte `'MAC '` ASCII magic ([`header::MAGIC`]),
//! - 2-byte little-endian `version` field (worked example: `3920` =
//!   v3.92), and
//! - 2-byte little-endian `compression_level` field with the
//!   documented named profiles ([`header::CompressionLevel::Fast`] /
//!   [`Normal`][`header::CompressionLevel::Normal`] /
//!   [`High`][`header::CompressionLevel::High`] /
//!   [`ExtraHigh`][`header::CompressionLevel::ExtraHigh`] /
//!   [`Insane`][`header::CompressionLevel::Insane`]).
//!
//! Phase 1 also exposes the stereo-channel decorrelation
//! reconstructor the wiki §"Channel Correlation" pins
//! ([`decorrelate::reconstruct_pair`] +
//! [`decorrelate::reconstruct_pair_arith_shift`] +
//! [`decorrelate::reconstruct_block`] +
//! [`decorrelate::reconstruct_block_arith_shift`] +
//! [`decorrelate::decorrelate_pair`]). The closed-form recipe
//! `R = X - Y/2`, `L = R + Y` is the **only** algebra the staged
//! docs commit to for the channel-decorrelation layer, so we ship it
//! as a standalone primitive that a future per-version pipeline can
//! plug in unchanged.
//!
//! Phase 1 also exposes the adaptive IIR-predictor **per-value step**
//! the wiki §"IIR Filtering" pins ([`predictor::predict_step`] +
//! [`predictor::predict_step_self_ref`] + [`predictor::predict_dot`] +
//! [`predictor::adapt_sign`]). The snapshot fixes the prediction dot
//! product, the sign-of-input adaptation of the coefficient vector, and
//! `out = in + t`; it explicitly declines to pin the trailing
//! "correct delta[] array - different for many versions" history
//! maintenance, so the step primitive leaves the history window to the
//! caller rather than guessing the unpinned per-version ring update.
//!
//! Phase 2 adds the **range-coder residual frequency model** and the
//! **per-level adaptive-filter cascade configuration** the clean-room
//! tables under `docs/audio/ape-cleanroom/tables/` pin as functional
//! data ([`freq_model`] + [`filter_config`]). The frequency model ships
//! the two version-split cumulative-frequency tables (`< 3990` vs
//! `>= 3990`), the symbol ↔ cumulative-frequency interval lookups the
//! table shape dictates, and the documented scalar bounds
//! (`MODEL_ELEMENTS = 64`, `RANGE_TOTAL_WIDTH = 65536`). It also ships
//! the extractor's **independently-transcribed per-symbol width tables**
//! ([`freq_model::FREQS_LE3980`] / [`freq_model::FREQS_GE3990`] +
//! [`freq_model::freqs_for_version`] + [`freq_model::symbol_width`]),
//! cross-checked at test time against the cumulative tables' successive
//! differences — a provenance guarantee the derived widths could not
//! give. The filter
//! config ships the `(order, shift)` cascade — fast `1000` runs no
//! adaptive filter, insane `5000` runs a three-stage `1280/256/16`
//! cascade.
//!
//! Phase 2 also exposes the **scalar range-coder / predictor constants**
//! the extractor pinned in `tables/scalars.csv` ([`scalars`]) and the two
//! closed forms the scalar `role` text spells out verbatim — the
//! **stage-1 order-1 integer prediction** `x * 31 >> 5`
//! ([`scalars::stage1_predict`]) and the `>= 3990` value-decode **`KSum`
//! pivot** `max(ksum / 32, 1)` ([`scalars::ksum_pivot`]). Both are
//! stateless closed forms distinct from the adaptive cascade recurrence.
//! The `predictor_history_seed` (`317`) scalar is surfaced as a named
//! constant for a later phase, and the recurrences *around* the pivot
//! (how `KSum` accumulates across decoded values; how the pivot splits a
//! value into range-coded parts) are narrative the staged tables do not
//! pin, so no logic is wired around those.
//!
//! Phase 3 assembles the pinned pieces into the decode pipeline shape:
//! the [`cascade`] module walks the pinned per-value recurrence over
//! whole buffers and chains the 1-3 pinned per-level stages (with the
//! unpinned per-version `delta[]` maintenance **injected** as a
//! `policy(residual, filtered)` closure, so encode/decode round-trips
//! exactly for any policy), and the [`pipeline`] module wires the wiki
//! §"General Decoding Process" stage ordering verbatim behind a
//! [`pipeline::DeltaSource`] / [`pipeline::DeltaSink`] entropy
//! boundary. The pipeline round-trips PCM end-to-end in
//! self-consistency across all five pinned level cascades.
//!
//! Phase 4 lands the real-file layers the staged
//! `docs/audio/ape/format-reference.md` pins: the carryless range
//! decoder ([`range_coder`], §2.1–§2.4, with a crate-derived encoder
//! mirror), the per-residual entropy codec for both version paths
//! ([`entropy`], §2.5–§2.9, per-frame init injected as
//! [`entropy::EntropyInit`]), the full per-version header/tail
//! extraction ([`file_header`], §1 — both eras, descriptors, seek
//! tables, derived quantities), the vendor frame layout established
//! black-box against reference-binary fixtures ([`frame`] — CRC/flags
//! prologue, LE-word bit array, per-frame state init, stereo
//! interleave), and the whole-file facade ([`decoder::ApeDecoder`] +
//! [`decoder::FrameDeltaSource`] wiring the entropy layer behind the
//! [`pipeline::DeltaSource`] boundary).
//!
//! Phase 5 closes the arc with the staged format reference's §6: the
//! adaptive FIR stage with the per-version `delta[]` rule
//! ([`nn_filter`]), the integer offset predictors + scaled
//! first-order stage with the §6.2 version dispatch ([`predict`]),
//! the §6.1/§6.9 frame walk, decorrelation orientation, and sample
//! reassembly ([`pcm`]), the PCM-emitting decoder facade
//! ([`decoder::ApeDecoder::decode_all_bytes`]), and the framework
//! registration (`registry`).
//!
//! Later work added, from the vendor tool's observable behaviour
//! (the staged reference does not describe them): streams of three to
//! thirty-two channels ([`pcm`]) and 32-bit samples (the wide paths of
//! [`entropy`], [`nn_filter`] and [`predict`]).
//!
//! Out of scope: decoding files below version 3.93 (§6.2 — residual
//! arrays are returned instead), any confirmation of the pre-3.99
//! branches against genuine archived streams (synthetic round trips
//! lock them self-consistently only), seven-channel 16 / 24-bit
//! streams, and tag blocks.
//!
//! ## Allowed reference material (clean-room wall)
//!
//! Three staged sources were consulted: the format reference at
//! `docs/audio/ape/format-reference.md`, the workspace-local mirror of
//! the multimedia.cx wiki page at
//! `docs/audio/ape/wiki/Monkeys_Audio.wiki`, and the clean-room
//! extractor tables under `docs/audio/ape-cleanroom/tables/`. No
//! external implementation source of any kind, and no online lookups,
//! were used. The vendor console **binary** and a second black-box
//! decoder were invoked strictly as opaque tools over engineered PCM
//! inputs — to pin the frame-layout facts the format reference marks
//! as measured, to establish the multichannel and 32-bit layouts, and
//! to produce the committed test fixtures.
//!
//! ## Quick example
//!
//! ```
//! use oxideav_ape::header::{CompressionLevel, HeaderPrefix};
//!
//! // 'MAC ' + 3920 (v3.92, the wiki's worked example) + 2000 (normal).
//! let bytes = [b'M', b'A', b'C', b' ', 0x50, 0x0F, 0xD0, 0x07];
//! let h = HeaderPrefix::parse(&bytes).unwrap();
//! assert_eq!(h.version(), (3, 92));
//! assert_eq!(h.compression_level, CompressionLevel::Normal);
//! assert_eq!(h.header_tail_offset, 8);
//! ```
//!
//! ## Crate features
//!
//! | Feature    | Default | Effect                                                                 |
//! |------------|:-------:|------------------------------------------------------------------------|
//! | `registry` | yes     | Pulls in `oxideav-core` and registers the codec (decoder + encoder, payload magic) and the container (demuxer, muxer, probe). |
//!
//! `default-features = false` gives a standalone build — the whole
//! decoder and encoder with no framework dependency; only the registry
//! adapters and the container module are left out.

#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[doc(hidden)]
pub mod cascade;
pub mod config;
#[cfg(feature = "registry")]
pub mod container;
pub mod decoder;
#[doc(hidden)]
pub mod decorrelate;
pub mod encoder;
#[doc(hidden)]
pub mod entropy;
pub mod error;
pub mod file_header;
#[doc(hidden)]
pub mod filter_config;
#[doc(hidden)]
pub mod frame;
#[doc(hidden)]
pub mod freq_model;
pub mod header;
#[doc(hidden)]
pub mod md5;
#[doc(hidden)]
pub mod nn_filter;
#[doc(hidden)]
pub mod pcm;
#[doc(hidden)]
pub mod pipeline;
#[doc(hidden)]
pub mod predict;
#[doc(hidden)]
pub mod predictor;
#[doc(hidden)]
pub mod range_coder;
#[cfg(feature = "registry")]
pub mod registry;
#[doc(hidden)]
pub mod scalars;
pub mod writer;

#[doc(hidden)]
pub use cascade::{
    StageState, cascade_decode, cascade_encode, filter_stage_decode, filter_stage_encode,
};
pub use config::StreamConfig;
#[doc(hidden)]
pub use decoder::FrameDeltaSource;
pub use decoder::{ApeDecoder, FrameDecode};
#[doc(hidden)]
pub use decorrelate::{
    decorrelate_pair, decorrelate_pair_arith_shift, reconstruct_block,
    reconstruct_block_arith_shift, reconstruct_pair, reconstruct_pair_arith_shift,
};
pub use encoder::{
    ApeEncoder, DEFAULT_BLOCKS_PER_FRAME, EncodedFrame, EncoderConfig, WavSplit, encode_pcm,
    encode_wav,
};
#[doc(hidden)]
pub use entropy::{
    EntropyInit, K_SUM_MIN_BOUNDARY, ResidualDecoder, ResidualEncoder, fold_residual,
    unfold_residual,
};
pub use error::{Error, Result};
pub use file_header::{ApeDescriptor, FileInfo, FormatFlags};
#[doc(hidden)]
pub use filter_config::{
    FILTER_STAGES, FilterCascade, FilterStage, MAX_CASCADE_DEPTH, cascade_for_level,
};
pub use frame::FrameFlags;
#[doc(hidden)]
pub use frame::{FRAME_ENTROPY_INIT, FramePrologue, FrameResiduals, crc32, decode_frame_residuals};
#[doc(hidden)]
pub use freq_model::{
    COUNTS_GE3990, COUNTS_LE3980, FREQ_MODEL_VERSION_SPLIT, FREQS_GE3990, FREQS_LE3980,
    MODEL_ELEMENTS, POWERS_OF_TWO_MINUS_ONE, RANGE_OVERFLOW_SHIFT, RANGE_TOTAL_WIDTH,
    counts_for_version, freqs_for_version, symbol_for_cum_freq, symbol_interval, symbol_width,
};
pub use header::{CompressionLevel, FILE_EXTENSION, HEADER_PREFIX_LEN, HeaderPrefix, MAGIC};
#[doc(hidden)]
pub use nn_filter::{DELTA_ERA_SPLIT_VERSION, DeltaEra, NN_WINDOW, NnFilter};
#[doc(hidden)]
pub use pcm::{
    deinterleave_pcm_bytes, frame_pcm, interleave_pcm_bytes, pcm_to_coded_arrays,
    reconstruct_sample_pair,
};
#[doc(hidden)]
pub use pipeline::{
    CorrelationRounding, DeltaSink, DeltaSource, FrameChannels, decode_frame, encode_frame,
};
#[doc(hidden)]
pub use predict::{
    ArrayPredictor, CROSS_TERM_VERSION, FirstOrderFilter, OFFSET_WEIGHT_SEEDS, OffsetPredictor3930,
    OffsetPredictor3950, PREDICTOR_MIN_VERSION,
};
#[doc(hidden)]
pub use predictor::{
    adapt_sign, predict_dot, predict_step, predict_step_self_ref, residual_step,
    residual_step_self_ref,
};
#[doc(hidden)]
pub use range_coder::{BitInput, RangeDecoder, RangeEncoder};
#[doc(hidden)]
pub use scalars::{
    KSUM_PIVOT_DIVISOR, PREDICTOR_HISTORY_SEED, STAGE1_FILTER_SHIFT, STAGE1_FILTER_WEIGHT,
    ksum_pivot, stage1_predict,
};
pub use writer::ENCODER_FILE_VERSION;
#[doc(hidden)]
pub use writer::{FileLayout, canonical_wav_header, to_le_word_layout};

/// Crate identifier used by the future `oxideav-core` registry entry.
pub const CRATE_NAME: &str = "oxideav-ape";

/// Identify whether `bytes` opens with the `'MAC '` magic. Cheap
/// O(1) probe a container demuxer can use to route to this crate
/// without committing to a full prefix parse.
pub fn is_ape_magic(bytes: &[u8]) -> bool {
    bytes.len() >= header::MAGIC.len() && bytes[..header::MAGIC.len()] == header::MAGIC
}

/// `oxideav-core` framework hook — the stable identifier the
/// umbrella's `make_codec_list` audit logs. The full registration
/// (decoder factory + `'MAC '` payload-magic claim) lives in
/// [`registry::register`], declared to the framework via
/// `oxideav_core::register!`.
#[cfg(feature = "registry")]
pub fn registry_name() -> &'static str {
    CRATE_NAME
}

#[cfg(feature = "registry")]
pub use container::{ApeDemuxer, ApeMuxer, FramePacket, StreamHeader};
#[cfg(feature = "registry")]
pub use registry::{
    ApeEncoderOptions, CODEC_ID, FrameworkDecoder, FrameworkEncoder, bits_for_sample_format,
    make_decoder, make_encoder, register,
};

/// Crate-root re-export of the `oxideav_core::register!`-generated
/// dispatch entry. The macro expands inside [`registry`], but the
/// framework's `register_all` contract calls
/// `oxideav_ape::__oxideav_entry(ctx)` at the crate root.
#[cfg(feature = "registry")]
#[doc(hidden)]
pub use registry::__oxideav_entry;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crate_name_constant_is_stable() {
        assert_eq!(CRATE_NAME, "oxideav-ape");
    }

    #[test]
    fn magic_probe_accepts_well_formed_prefix() {
        assert!(is_ape_magic(b"MAC \x50\x0F\xD0\x07"));
    }

    #[test]
    fn magic_probe_rejects_short_buffer() {
        assert!(!is_ape_magic(b"MAC"));
        assert!(!is_ape_magic(b""));
    }

    #[test]
    fn magic_probe_rejects_wrong_magic() {
        assert!(!is_ape_magic(b"OggS\x00\x00\x00\x00"));
        // 'MAC!' is the most plausible single-byte typo.
        assert!(!is_ape_magic(b"MAC!\x50\x0F\xD0\x07"));
    }

    #[test]
    fn header_prefix_reexport_round_trips() {
        let h = HeaderPrefix {
            version_raw: 3920,
            compression_level: CompressionLevel::Normal,
            header_tail_offset: HEADER_PREFIX_LEN,
        };
        let bytes = h.encode_prefix();
        assert!(is_ape_magic(&bytes));
        let parsed = HeaderPrefix::parse(&bytes).unwrap();
        assert_eq!(parsed, h);
    }

    #[cfg(feature = "registry")]
    #[test]
    fn registry_name_matches_crate_name_constant() {
        assert_eq!(registry_name(), CRATE_NAME);
    }
}
