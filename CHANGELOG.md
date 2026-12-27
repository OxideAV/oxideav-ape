# Changelog

All notable changes to this crate are documented in this file. The
format is loosely based on [Keep a Changelog] and the crate adheres to
[Semantic Versioning] from `0.1.0` onward.

[Keep a Changelog]: https://keepachangelog.com/en/1.1.0/
[Semantic Versioning]: https://semver.org/spec/v2.0.0.html

## [Unreleased]

## [0.0.7](https://github.com/OxideAV/oxideav-ape/compare/v0.0.6...v0.0.7) - 2026-12-27

### Other

- Require oxideav-core 0.3

## [0.0.6](https://github.com/OxideAV/oxideav-ape/compare/v0.0.5...v0.0.6) - 2026-12-13

### Other

- keep ape README examples compilable
- bound the header read and the bytes one frame may claim
- layout corpus count is 123 of 125
- measured interoperability, limits and throughput; crate docs
- Decode 1.8-2.2x, encode 1.6-2.2x faster; output unchanged
- Output limits tied to the input, fuzz targets, daily fuzz workflow
- Registry container: seekable frame-packet demuxer, muxer, probe
- Multichannel (3-32 ch) and 32-bit streams, both directions (observed behaviour)
- Checked arithmetic on the coder, encoder and container-writer paths
- Validate every header-declared quantity at parse; total accessors
- API hygiene: non_exhaustive records + enums, builders, hidden internals

### Security

- `FileInfo::parse` validates every header-declared quantity and
  returns a typed error instead of handing out a description no stream
  can have: a frame-data length that overflows the file offset space
  (the reported `audio_data_end()` overflow — a debug-build panic and a
  release-build wrap), a zero sample rate, a channel count outside
  1..=32, a bit depth outside {8, 16, 24, 32}, a blocks-per-frame value
  of zero or above the accepted bound, a final frame longer than a full
  one, and a seek table that is short, not strictly increasing, not
  anchored at the frame data or pointing outside the declared payload.
  Seek-table and WAV-header blocks are bounds-checked against the
  buffer before anything is sized by them.
- Every `FileInfo` accessor is total and behaves identically in debug
  and release builds.
- The frame decoder refuses a block count the bytes present cannot hold
  (every coded value costs more than one bit of payload), stops on a
  payload cut short, and no longer builds sample arrays for frames
  flagged silent.
- Output limits: `ApeDecoder` holds the PCM one call may produce to a
  limit tied to the input length by default (64 MiB + 4096 bytes per
  input byte; `with_output_limit` changes it), because a few bytes of
  flagged silence legitimately stand for megabytes of audio. The
  registry decoder honours `DecoderLimits::max_alloc_bytes_per_frame`.
  Exceeding either is the new `Error::LimitExceeded` /
  `ResourceExhausted`, raised before allocating.
- The demuxer reads at most 64 MiB of header region and refuses a
  frame whose seek-table span is far larger than its audio.
- Checked arithmetic in the range coder (shift widths), the bit input
  (word addressing), the encoder (bit-depth range, 32-bit seek-table
  offsets, WAV chunk walking) and the synthesised WAV header.
- A `fuzz/` crate with four targets (header parse, arbitrary-bytes
  decode through every entry point, valid stream with mutated frames,
  encode → decode round trip) and a daily fuzz workflow.

### Added

- **Streams of 3 to 32 channels**, decode and encode. One coded array
  per channel through its own mono-form predictor chain; at 16 and 24
  bits the pairs (0,1) (2,3) of a 4-channel stream, (0,1) (4,5) of a
  6-channel stream and (0,1) (4,5) (6,7) of an 8-to-32-channel stream
  carry the average / difference transform. Seven channels at 16 / 24
  bits are refused (the vendor tool does not decode its own output for
  that shape). Established black-box; not in the staged reference.
- **32-bit sample streams**, decode and encode (`S32` through the
  registry). Established black-box; not in the staged reference.
- Level-5000 frames of 1179648 blocks decode (the previous 2²⁰ guard
  refused them).
- A buffer that ends before the declared frame data still decodes the
  frames it holds; a file with a junk prefix decodes whether its seek
  table counts from the buffer start or from the magic.
- Registry container `ape`: a seekable demuxer handing out one packet
  per APE frame (`pts` = first block, every packet a key frame,
  sample-exact seeking by dropping `target - landed` blocks), a muxer
  for the encoder's whole-file packet, and a content probe.
  `StreamHeader` / `FramePacket` describe the demuxer-to-decoder
  carriage; `FrameworkDecoder::for_frames` / `with_limits`.
- The registry decoder reports `output_params`; the registry encoder
  accepts its options under `ape.*` and ignores keys under another
  container's namespace.
- `FileInfo::duration_micros`, `pcm_bytes`, `frame_first_block`,
  `locate_block`, `frame_offset_in_audio`; `MAX_CHANNELS`,
  `MAX_BLOCKS_PER_FRAME`; `Error::Unsupported`, `Error::LimitExceeded`.
- `examples/apetool` (decode / encode / info over the standalone API)
  and `benches/throughput` (× real time per level).

- `with_<field>` builder setters on `EncoderConfig`, `HeaderPrefix`
  and `ApeEncoderOptions`, so callers build them from `new()` /
  `Default` without struct literals.

### Changed

- Faster, output unchanged (`benches/throughput`, 44.1 kHz stereo,
  × real time, 16-bit): decode 275 → 479 (level 1000), 198 → 351
  (2000), 164 → 348 (3000), 113 → 239 (4000), 63 → 108 (5000); encode
  327 → 514, 222 → 361, 172 → 341, 111 → 233, 60 → 106. The adaptive
  filter's dot product and weight update vectorise, the overflow-symbol
  lookup is a short linear scan, a byte-aligned bit-array read is one
  load, the frame CRC is table-driven, and the offset predictor keeps
  only the history it reads.
- A header the parser used to accept and fail on later (seek entries
  outside the payload, absurd sound parameters) is now refused by
  `FileInfo::parse` / `ApeDecoder::new` itself.
- `ApeDecoder::decode_all_bytes` checks the stream's decoded size
  against the output limit and reserves it fallibly up front.
- `#[non_exhaustive]` on the records `EncoderConfig`, `EncodedFrame`,
  `WavSplit`, `ApeDescriptor`, `FileInfo`, `HeaderPrefix`,
  `ApeEncoderOptions` and on the enums `Error` and `FrameDecode`.
  `CompressionLevel` stays exhaustive (the format's five levels).
- `#[doc(hidden)]` on the internal modules `cascade`, `decorrelate`,
  `entropy`, `filter_config`, `frame`, `freq_model`, `md5`,
  `nn_filter`, `pcm`, `pipeline`, `predict`, `predictor`,
  `range_coder`, `scalars` and their crate-root re-exports (except
  `FrameFlags`, which `EncodedFrame` carries), plus
  `FrameDeltaSource`, `FileLayout`, `canonical_wav_header` and
  `to_le_word_layout`.

## [0.0.5](https://github.com/OxideAV/oxideav-ape/compare/v0.0.4...v0.0.5) - 2026-10-23

### Other

- edition 2024, MSRV 1.95

### Changed

- edition 2024, MSRV 1.95.

## [0.0.4](https://github.com/OxideAV/oxideav-ape/compare/v0.0.3...v0.0.4) - 2026-08-30

### Other

- registry tests: U8/S24 whole loops, encoder determinism, single-shot contract
- codec-complete refresh — encoder status, validation results, settled MD5 gap
- encoder factory + framework Encoder adapter (dual API)
- encoder round-trip suite — fixture re-encode parity + synthetic battery
- encoder core — full 3990 encode pipeline, container writer, cFileMD5

### Added

- A real Monkey's Audio **encoder**: PCM -> complete 3990-era `.ape`
  files at all five compression levels and 8/16/24-bit depths — frame
  flags (silence / pseudo-stereo), the full predictor + entropy
  inverse with per-sample stereo interleave, the frame prologue/pad
  and LE-word audio-region layout, and the new-era container
  (descriptor, header, seek table, WAV-header / terminating-blob
  pass-through, `cFileMD5` via a self-contained RFC 1321 MD5 module).
  `ApeEncoder` streams input in any chunking with chunking-invariant
  output; `encode_pcm` / `encode_wav` are the one-shot forms;
  `writer::FileLayout` reproduces every vendor fixture byte-for-byte
  from parsed fields, digest included. Validated black-box against
  the reference console binary both directions at every level and
  depth (byte-exact decode + whole-file verify), with compressed
  sizes equal to the vendor's to within the final coder-flush bytes.
- Framework **encoder factory**: `register()` now wires
  `make_encoder` (dual-API convention) with the schema-validated
  `ApeEncoderOptions` (`compression_level` label or raw code,
  `blocks_per_frame`); `FrameworkEncoder` mirrors the decoder's
  whole-file packet contract.
- `pcm::deinterleave_pcm_bytes` (the §6.9 inverse),
  `Error::InvalidInput` for encoder-input rejection, and
  `writer::canonical_wav_header`.

### Changed

- `RangeEncoder::finish` renormalises before the four flush bytes, so
  a sequential frame walk that finalises per the staged §6.10.3 rule
  lands exactly on the next frame's first byte (trailing zero bytes
  only; decoding is unaffected).
- The `cFileMD5` terminating-blob position — previously a staged §1.8
  GAP — is settled black-box and implemented: the blob folds into the
  digest immediately after the frame data.

## [0.0.3](https://github.com/OxideAV/oxideav-ape/compare/v0.0.2...v0.0.3) - 2026-08-23

### Other

- re-export the framework dispatch entry at the crate root
- corruption/truncation sweeps through the full PCM + CRC path
- decoder-complete refresh — README, lib narrative, stale notes
- encode mirrors + synthetic whole-file round-trips for the source-only branches
- registry wire-up — framework decoder factory + 'MAC ' payload-magic claim
- predictor cascade lands — whole-file PCM decode, byte-exact on the full fixture corpus
- multi-frame geometry + allocation guard + real-file docs refresh
- full header/tail extraction + vendor frame layer — real-file entropy decode lands
- range decoder + residual entropy codec from the staged format reference §2

### Fixed

- Re-export the framework dispatch entry (`__oxideav_entry`) at the
  crate root (`#[doc(hidden)]`). The registration macro expands inside
  the `registry` module, but the aggregator's `register_all` contract
  calls the entry at the crate root — without the re-export, enabling
  this crate through the aggregator failed to compile.

### Changed

- Documentation refresh to decoder-complete status: README rewritten
  (whole-file quick example, "Predictor chain (§6)" and "Framework
  registration" sections, GAP-list-aligned out-of-scope, clean-room
  wall updated for the §6 staging), lib-level phase narrative brought
  current, stale "awaits the predictor docs" notes in the frame /
  freq-model / wiki-predictor sections corrected, crate `description`
  updated. No code changes.

### Added

- **Predictor-chain encode mirrors + synthetic whole-file
  round-trips** for the branches the staged reference marks
  source-only / corpus-unreachable (§6.13):
  `ArrayPredictor::encode`, `OffsetPredictor3950::step_encode`,
  `OffsetPredictor3930::step_encode`, `pcm::pcm_to_coded_arrays`
  (frame-level inverse incl. the §6.9 encode-direction correlation),
  and `ResidualEncoder::running_state` (per-channel state juggling
  mirror). A new `tests/synthetic_roundtrip.rs` suite assembles
  complete synthetic `.ape` files — old-era flat headers and new-era
  descriptors, §4.1 LE-word payload layout, stored per-frame CRCs —
  and asserts byte-exact PCM recovery through
  `ApeDecoder::decode_all_bytes` across: the 3930–3949 single-arm
  predictor form, the era-B `delta[]` rule (3950/3970), every
  compression level at four old-era versions, the version-3980
  new-header + old-entropy combination, the 3990 deep cascades
  (3000/4000/5000), the `< 3990` wide-`k` split boundary, old-era
  multi-frame word-grid sharing, and 8-/24-bit reassembly (the
  24-bit high-magnitude case drives the §2.6 radix-split and 32-bit
  overflow-escape coder branches). Self-consistency only — real
  pre-3990 conformance still needs an archived stream (staged GAP) —
  but every source-only decode branch is now regression-locked.

- **Framework registration** (`registry` feature) — the crate now
  declares itself to `oxideav-core`: `registry::register` installs
  the `"ape"` codec id with a decoder factory and the `'MAC '`
  payload-magic claim, `oxideav_core::register!` exposes the canonical
  entry point, and `make_decoder` is the direct factory alongside it.
  `FrameworkDecoder` is the packet-facing adapter (whole-file
  contract: Monkey's Audio is a self-contained format, so the file's
  bytes stream in via one or more packets and one CRC-verified
  interleaved `AudioFrame` per APE frame streams out, with
  block-accurate `pts`). `ApeDecoder::from_parsed` rebinds an
  already-parsed `FileInfo` so per-frame decode skips re-walking the
  header/tail; `registry::sample_format_for` maps the §6.9 bit depths
  onto framework sample formats.

- **Whole-file PCM decode — byte-exact.** The staged format
  reference's §6 predictor chapters close the last open stage between
  residual arrays and PCM; all seven vendor-encoded fixtures now
  decode **byte-for-byte identically** to the staged reference PCM,
  every frame's stored CRC agreeing.
- `nn_filter` module — the §6.5 adaptive FIR stage: 16-bit weight
  vector, 512-window rolling input/`delta[]` buffers, the 32-bit
  wrapping dot product, the pre-output sign-sign weight update
  (negative input adds the per-tap step), the half-LSB rounding
  constant before the per-stage shift, the saturated `i16` history
  narrow, and the §6.6 per-version `delta[]` maintenance rule (era A
  `>= 3980`: magnitudes 32/16/8 gated by a truncating running average,
  lag-{1,2,8} decays; era B `< 3980`: magnitude 4, lag-{4,8} decays),
  plus a crate-derived encode mirror exercising exact round-trips over
  every staged `(order, shift)` stage in both eras.
- `predict` module — the §6.3 stage composition (FIR cascade applied
  in reverse construction order → integer offset predictor → scaled
  first-order stage): `OffsetPredictor3950` (§6.7.1 — two arms, 4 + 5
  taps over first-difference history slots, weight seeds
  `360/317/-109/98`, cross arm at half weight, fixed `>> 10`, unit-step
  sign-sign adaptation, the compress-form first-order filter on the
  cross term), `OffsetPredictor3930` (§6.7.2 — single arm, fixed
  `>> 9`, order-1 stage folded in), `FirstOrderFilter` (§6.8 both
  directions), and `ArrayPredictor` with the §6.2 version dispatch and
  the §6.4 level-5000 filter-construction quirk.
- `pcm` module — the §6.1 per-block frame walk (Y-then-X coded order
  with cross terms for `>= 3950`; X-then-Y without for 3930–3949;
  mono / pseudo-stereo / partial-silence shapes), the §6.9
  decorrelation orientation (`s0 = X - Y/2` truncating, `s1 = s0 + Y`,
  X = average-type / Y = difference-type), and the §6.9 per-bit-depth
  interleaved sample reassembly (8/16/24-bit).
- `ApeDecoder::decode_frame_pcm` / `decode_frame_bytes` (stored
  interleaved byte order, stored-CRC-verified) /
  `decode_all_bytes` (whole file, every frame verified);
  `decode_frame` now returns exact PCM for every file of version 3930+
  and falls back to residual arrays only below 3930 (the predictor
  form §6.2 leaves unpinned).
- Fixture suite upgraded to full byte-exactness: per-frame stored-CRC
  verification plus whole-file CRC-32 pins against the staged
  reference PCM for all seven fixtures, engineered-shape assertions
  (exact silence, tone channel equality, noise bounds, the
  single-spike frame), and a corrupted-payload CRC-rejection test.

- `range_coder` module — the carryless byte-oriented range decoder the
  staged format reference §2 pins (constants, §2.2 word-addressed byte
  input, §2.3 renormalisation with the 9-bit carry window, §2.4
  decode-culfreq / decode-and-consume / interval narrowing, and the
  §2.6 arbitrary-radix base decode), plus a crate-derived encoder
  mirror used to exercise the decode round-trip.
- `entropy` module — the per-residual decode for both version paths
  (§2.6 pivot/overflow decode for `>= 3990`, §2.7 adaptive-`k` decode
  for `< 3990` including the 3910 wide-`k` split), the §2.8 KSum
  recurrence and `K_SUM_MIN_BOUNDARY` adaptive-`k` ladder (staged as a
  CSV data table), the §2.9 signed unfold, and a crate-derived encoder
  mirror; the per-frame `k`/`KSum` reset is a staged GAP and enters as
  an explicit `EntropyInit` parameter.
- `Error::CorruptStream` variant for entropy-stream states a
  well-formed stream cannot produce.
- `file_header` module — the full §1 per-version header/tail layout:
  the ≥ 3980 descriptor (alignment gap, forward-compat length skips,
  64-bit frame-data count, MD5) + header block, the < 3980 flat header
  with the pinned peak/seek-count/WAV-blob/seek-table tail order and
  the ≤ 3800 seek bit table, §1.4 derived blocks-per-frame, §1.6
  format flags with the old-era bits-per-sample rule, §1.7 derived
  quantities, junk-prefix magic scan, and seek-table frame slicing.
  `Error::Malformed` / `Error::NonFinalized` cover the layout
  invariants.
- `frame` module — the vendor per-frame layout, established black-box
  against reference-encoder fixtures (the staged reference marks frame
  priming and state reset as GAPs): the CRC/flags prologue
  (`crc32(frame PCM) >> 1` + bit-31 flags marker; silence /
  pseudo-stereo flag bits), the little-endian 32-bit word load behind
  the §2.2 bit-array addressing, the one-byte structural pad before
  the coder payload, the per-frame per-channel running-state init
  (`KSum = 16384`), and per-sample stereo interleaving with
  independent channel states.
- `decoder` module — `ApeDecoder` whole-file facade (header parse +
  frame slicing + entropy decode; exact PCM for flag-determined silent
  frames, residual arrays otherwise, per-frame CRC verification) and
  `FrameDeltaSource`, wiring the real entropy layer behind the
  pipeline's `DeltaSource` boundary.
- Vendor-encoded test fixtures (`tests/fixtures/*.ape`, reference
  console encoder v13.18 over engineered PCM) with real-file
  regression tests: bit-exact zero-run decode, first-sample residual
  identities, full-payload coder consumption, silent-frame PCM + CRC
  round-trips.
- Multi-frame geometry (pinned black-box with a two-frame fixture
  whose second frame starts word-unaligned): the frame bit array's
  word grid is anchored at the **audio-data start** and shared by all
  frames, and the prologue words are read *through* that bit array —
  `decode_frame_residuals` now takes the audio region + frame byte
  offset, and `ApeDecoder` gained `audio_region()`.
- `MAX_FRAME_BLOCKS` allocation guard: a corrupted
  blocks-per-frame/final-frame-blocks header can no longer drive
  multi-gigabyte residual allocations (found by the fixture corruption
  sweep, which is now part of the test suite).
- Root re-exports for the new layers (`ApeDecoder`, `FrameDecode`,
  `FrameDeltaSource`, `FileInfo`, `FrameResiduals`, `ResidualDecoder`
  / `ResidualEncoder`, `RangeDecoder` / `RangeEncoder`, `crc32`, …).

## [0.0.2](https://github.com/OxideAV/oxideav-ape/compare/v0.0.1...v0.0.2) - 2026-07-07

### Other

- README — StreamConfig dispatch section with worked example
- StreamConfig — one-shot version/level dispatch from the parsed header prefix
- docs refresh — status overview, cascade/pipeline README sections, rewritten out-of-scope list
- hardening sweep — wrapping correlation algebra + exhaustive inverse/header sweeps
- pipeline module — General Decoding Process frame walk over a DeltaSource boundary
- cascade module — buffer stage runner + five-level cascade walk, policy-injected
- residual_step — encoder-direction inverse of the pinned predictor step
- wire ksum_pivot — the second closed form the scalars.csv role text pins
- add CI / crates.io / docs.rs / MIT-license badges
- FilterCascade aggregate view over pinned (order, shift) cascade data
- ship per-symbol freq width tables (freqs_le3980/ge3990) + provenance cross-check
- scalars module — pinned scalar constants + stage-1 order-1 integer prediction
- range-coder frequency model + per-level filter cascade from cleanroom tables
- refresh to current status, drop per-round changelog cruft
- Phase 1: adaptive IIR-predictor per-value step (wiki §"IIR Filtering")
- Phase 1: stereo channel-decorrelation reconstructor (wiki §"Channel Correlation")
- drop release-plz.toml — use release-plz defaults across the workspace
- Phase 1 depth: const-fn accessors + HeaderPrefix::new + Default + FILE_EXTENSION
- Phase 1 depth: Hash + Ord on CompressionLevel, major/minor accessors
- Phase 1 ergonomics: CompressionLevel::ALL + standard conversion traits
- Phase 1 polish: Display impls + single-byte-mutation coverage
- release v0.0.1

### Added

- **`StreamConfig` version/level dispatch** (new [`config`] module) —
  performs the two dispatches the staged material pins, once, from one
  parsed `HeaderPrefix`: the frequency-model version split
  (`counts`/`freqs` pair, `< 3990` vs `>= 3990`) and the per-level
  filter cascade. `from_header` / `from_bytes` constructors,
  `counts()` / `freqs()` / `cascade()` / `uses_ge3990_model()`
  accessors. No new constants and no new control flow beyond composing
  the two existing pinned selectors. 5 unit tests (worked-example
  selection, exact 3990 boundary, all-level cascades, error
  passthrough, counts/freqs pairing invariant; lib suite 130 → 135).

### Changed

- Documentation refresh: README gains a status overview plus sections
  for the cascade runner and frame pipeline; the "Out of scope" list
  is rewritten against the current surface (what is pinned vs. what
  waits on the unauthored cleanroom `spec/`); crate `description` and
  lib-level docs updated to match. No code changes.

### Added

- **Hostile-input hardening + exhaustive sweeps** — the four
  channel-correlation closed forms now use wrapping (mod 2^32)
  arithmetic, so `i32`-extreme decorrelated pairs cannot panic a debug
  build; the wrapping algebra adds and subtracts the identical `Y/2`
  term, making each spelling's decorrelate/reconstruct pair the exact
  identity for **every** input (no parity condition — the
  `decorrelate_pair` doc previously understated this). New tests: full
  `i32`-extreme round-trips both spellings, shift-spelling identity on
  odd negative `Y`, cross-spelling divergence characterisation
  (off-by-one exactly on odd negative `Y`), an exhaustive
  `symbol_for_cum_freq` inverse over all 65536 cumulative-frequency
  values × both tables (validated against an independent linear walk),
  and a `tests/frame_pipeline.rs` integration suite through the public
  re-export surface only: five-level stereo round-trip under a policy
  composed from the crate's own pinned closed forms
  (`stage1_predict` + `ksum_pivot`), cross-frame filter-state carry
  (with a fresh-state divergence counter-check), source-error
  propagation, and an exhaustive all-`u16` compression-level header
  sweep (exactly 5 accepted). Lib suite 126 → 130, +4 integration.

- **Frame-decode orchestrator** (new [`pipeline`] module) — wires the
  wiki §"General Decoding Process" stage ordering verbatim:
  `decode_frame` unpacks every channel's delta array (channel 0, then
  1), applies the caller's *"apply all IIR filters"* walk per array,
  then — stereo only — reconstructs `(L, R)` from the filtered
  `(X, Y)` pair. The unpinned entropy layer enters as the
  `DeltaSource` trait boundary (with `DeltaSink` as the encoder
  mirror), so whichever later phase pins the range decoder plugs in
  without reshaping the frame walk. `encode_frame` is the mirror walk
  (correlate → filter → pack); `FrameChannels` (mono/stereo) and
  `CorrelationRounding` (`Y/2` vs `Y>>1`, the documented ambiguity)
  parameterize the shape. Crate-local convention pending spec: array 0
  = `X`, array 1 = `Y`. Also adds `decorrelate_pair_arith_shift` (the
  exact inverse of `reconstruct_pair_arith_shift`, completing the
  spelling pair). 8 unit tests: stage-ordering trail, X/Y convention,
  rounding divergence on odd negative `Y`, error propagation, mono +
  stereo end-to-end round-trips across **all five pinned level
  cascades × both roundings** (lib suite 118 → 126).

- **Buffer-at-a-time stage runner + cascade walk** (new [`cascade`]
  module) — `filter_stage_decode` / `filter_stage_encode` apply the
  pinned per-value recurrence (aliased-window reading) over a whole
  residual buffer, and `cascade_decode` / `cascade_encode` chain the
  1-3 pinned per-level stages ("apply all IIR filters onto values"),
  defined as mutual inverses (encode walks `filter_index` ascending,
  decode descending) because the absolute orientation is unpinned.
  `StageState` owns the sliding window + `par[]` per stage (`zeroed`,
  `for_stage`, `for_cascade`, `with_initial`). The two unpinned parts
  are **injected, not guessed**: the per-version `delta[]` maintenance
  is a `policy(residual, filtered)` closure whose return advances the
  window — both directions hand the policy the identical pair, so
  encode/decode round-trips exactly for any policy — and the staged
  per-stage `shift`'s position in the recurrence is not consumed (the
  wiki recurrence carries no shift). 9 unit tests: order-0 identity,
  manual-loop anchor, PRNG-policy round-trips (orders 1/2/16/32),
  identical policy pairs both directions, full five-level cascade
  round-trip, stage-index dispatch order, fast-level no-op, mismatch,
  geometry (lib suite 109 → 118).

### Changed

- `predict_dot` accumulates with **wrapping** `i64` addition and the
  step's `out = in + t` narrows via `wrapping_add` — a single product
  is `<= 2^62` so realistic magnitudes never wrap, but an adversarial
  full-range buffer at the pinned order-1280 stage could previously
  panic a debug build. Wrapping keeps the forward/inverse steps exact
  mutual inverses across a wrapped accumulator.

- **Encoder-direction predictor-step inverse** ([`predictor`] module) —
  `residual_step` / `residual_step_self_ref`, the algebraic inverse of
  the pinned wiki §"IIR Filtering" per-value recurrence: `in = out - t`
  read against the same pre-adaptation `par[]`, followed by the
  identical sign-of-`in` adaptation. Introduces no new bitstream
  semantics (the pinned recurrence solved for the other variable) and
  gives the step pair an exact round-trip — samples *and* `par[]`
  trajectory — under **any** caller-supplied history policy, including
  across wrapping `i32` narrows. Adds 7 `predictor` unit tests (worked
  example inverse, recovered-sign adaptation, PRNG round-trip over
  orders 1/2/4/16 × 256 steps, wrap-exactness, order-0 identity,
  mismatch, self-ref aliasing; lib suite 102 → 109).

- **`ksum_pivot` closed form** ([`scalars`] module) — wires the second
  (and last) closed form the extractor's `scalars.csv` `role` text
  spells out verbatim: the `>= 3990` value-decode `KSum` pivot
  `max(KSum / KSUM_PIVOT_DIVISOR, 1)` (`max(ksum / 32, 1)`), as a
  `const fn` over a `u64` accumulator. The floor at `1` makes the pivot
  safe to divide by unconditionally. The surrounding recurrence — how
  `KSum` accumulates across decoded values and how the pivot splits a
  value into range-coded parts — remains unpinned narrative awaiting the
  cleanroom `spec/`, so only the pivot map itself is wired. Adds 5
  `scalars` unit tests (closed-form sweep incl. `u64::MAX`, floor
  region, never-zero, monotonicity, const-evaluability; lib suite
  97 → 102).

- **`FilterCascade` aggregate view** ([`filter_config`] module) — a
  fixed-capacity, no-alloc view over the same pinned `(order, shift)`
  cascade data `cascade_for_level` returns as a `Vec`. `for_level`
  gathers the 1-3 stages in `filter_index` application order into an
  inline buffer sized by the new `MAX_CASCADE_DEPTH = 3` constant; the
  view exposes `level()`, `stages()`, `len()`, `is_empty()` (true only
  for the fast / `1000` no-filter level's single `order == 0` stage),
  `stage(i)`, `total_order()` (the summed prediction-tap count a decode
  path uses to size its combined history window — `1280 + 256 + 16 =
  1552` for insane), and `max_order()` (the widest single stage). It is
  a pure reshaping of the Extractor-staged `filter_config.csv`: it
  introduces no control flow for *running* the stages over a residual
  buffer, which the staged tables do not pin. Adds 6 `filter_config`
  unit tests, cross-checking the inline view against the allocating
  `cascade_for_level` form (lib suite 91 → 97).
- **Per-symbol frequency width tables + cross-check** ([`freq_model`]
  module) — ships the clean-room extractor's two independently-staged
  per-symbol width tables (`freqs_le3980.csv` for `file_version < 3990`,
  `freqs_ge3990.csv` for `>= 3990`), copied byte-for-byte under
  `src/tables/` and parsed by the existing `const` CSV reader so no
  numeric literal is retyped. Exposes `FREQS_LE3980` / `FREQS_GE3990`,
  the `freqs_for_version` selector, and `symbol_width(freqs, s)` — the
  encoder-direction width lookup without a subtraction. These widths are
  transcribed from a different reference array than the cumulative
  `counts_*` tables, so the module now **asserts the two
  independently-extracted tables agree** (`freqs[s] == counts[s + 1] -
  counts[s]` for all 64 symbols, both version variants), and that each
  width table sums to `RANGE_TOTAL_WIDTH = 65536` — a provenance
  cross-check the previously-derived widths could not provide. Adds 7
  `freq_model` unit tests (lib suite 84 → 91). The range decoder's
  renormalisation / byte-input state machine remains out of scope: it is
  narrative the staged `tables/` do not pin and the cleanroom `spec/`
  directory has not yet been authored.
- **Scalar constants + stage-1 order-1 integer prediction**
  ([`scalars`] module) — loads the extractor's `scalars.csv` table
  (`docs/audio/ape-cleanroom/tables/`) byte-for-byte under `src/tables/`
  via `include_str!` + a `const` name-keyed CSV reader, so no numeric
  literal is retyped. Exposes all seven pinned scalars as named
  constants — `MODEL_ELEMENTS = 64`, `RANGE_OVERFLOW_TOTAL_WIDTH =
  65536`, `RANGE_OVERFLOW_SHIFT = 16`, `KSUM_PIVOT_DIVISOR = 32`,
  `STAGE1_FILTER_WEIGHT = 31`, `STAGE1_FILTER_SHIFT = 5`,
  `PREDICTOR_HISTORY_SEED = 317` — and ships the one closed form the
  scalar `role` text spells out verbatim: the stage-1 order-1 integer
  prediction `stage1_predict(x) = x * 31 >> 5` (arithmetic shift, `i64`
  intermediate, `const fn`). The cleanroom README lists the stage-1
  order-1 predictor as in-scope; it is a stateless closed form, distinct
  from the adaptive cascade recurrence. `KSUM_PIVOT_DIVISOR` and
  `PREDICTOR_HISTORY_SEED` are surfaced as data only — the recurrences
  they feed (the `>= 3990` `k`-parameter value decode and the
  per-version adaptation-window seeding) are narrative the staged tables
  do not pin, so no logic is wired around them. A cross-check test
  asserts the three shared bounds agree with the [`freq_model`] module's
  independently-sourced copies.
- **Range-coder residual frequency model** ([`freq_model`] module) —
  loads the two version-split cumulative symbol-frequency tables the
  clean-room extractor staged under `docs/audio/ape-cleanroom/tables/`
  (`counts_le3980` for `file_version < 3990`, `counts_ge3990` for
  `>= 3990`) plus
  the `powers_of_two_minus_one` bit-reader mask table. The four CSVs
  ship under `src/tables/` (byte-for-byte copies of the extractor
  files) and are parsed at compile time by a `const` CSV reader, so no
  numeric literal is retyped. Exposes `COUNTS_LE3980` / `COUNTS_GE3990`,
  the `counts_for_version` selector (boundary `FREQ_MODEL_VERSION_SPLIT
  = 3990`), the `symbol_interval` (symbol → `[low, width)`) and
  `symbol_for_cum_freq` (cumulative-frequency → symbol, binary search)
  lookups the table shape dictates, and the scalar bounds
  `MODEL_ELEMENTS = 64`, `RANGE_TOTAL_WIDTH = 65536`,
  `RANGE_OVERFLOW_SHIFT = 16`. The range decoder's renormalisation /
  byte-input state machine is *not* shipped — it is narrative the
  staged tables do not pin and the cleanroom `spec/` is not yet
  authored.
- **Adaptive-filter cascade configuration** ([`filter_config`] module)
  — loads the per-compression-level `(order, shift)` cascade from
  `tables/filter_config.csv` (also `include_str!`-loaded under
  `src/tables/`). Exposes `FILTER_STAGES`, the `FilterStage` struct, and
  `cascade_for_level`, which returns the 1-3 stages for a level in
  application order: fast `1000` runs a single `order == 0` (no-filter)
  stage; insane `5000` runs a three-stage `1280 (=1024+256) / 256 / 16`
  cascade.
- **Adaptive IIR-predictor per-value step** ([`predictor`] module) —
  transcribes the per-value recurrence the staged wiki §"IIR Filtering"
  pins: the order-`N` prediction dot product `t`, the sign-of-input
  adaptation of the coefficient vector `par[]`, and `out = in + t`.
  Exposes [`predictor::predict_step`] (explicit adaptation-reference
  window), [`predictor::predict_step_self_ref`] (adaptation window
  aliased to the prediction history — the reading where the snapshot's
  `delta[i]` and `delta[-order + i]` denote the same samples),
  [`predictor::predict_dot`] (the dot product alone), and
  [`predictor::adapt_sign`] (the `-1 / 0 / +1` branch selector). The
  step reads the prediction from `par[]` **before** the sign adaptation
  mutates it, matching the snapshot's statement order. All four are
  re-exported at the crate root. The trailing "correct delta[] array -
  different for many versions" history-maintenance line is the one part
  of the recurrence the staged docs decline to pin, so the step leaves
  the `delta[]` window to the caller rather than guessing the unpinned
  per-version ring update. Arithmetic is `i64`-accumulated with a
  wrapping narrow / wrapping `par[]` update so full-`i32` extremes do
  not panic in debug builds.
- `Error::PredictorOrderMismatch { history, par }` — surfaces a
  caller-side bug where the IIR-predictor step's history window and
  coefficient vector disagree on the predictor order. The binary
  `parse` path is statically forbidden from emitting this variant; the
  header anti-fuzz harness rejects it explicitly.
- **Stereo channel-decorrelation reconstructor**
  ([`decorrelate`] module) — implements the closed form the staged
  wiki §"Channel Correlation" pins:
  ```text
    R = X - Y / 2
    L = R + Y
  ```
  Exposes [`decorrelate::reconstruct_pair`] (Rust integer division)
  and [`decorrelate::reconstruct_pair_arith_shift`] (arithmetic right
  shift) side-by-side because the staged docs do not disambiguate
  which rounding the reference encoder uses; the two spellings agree
  for even `Y` and disagree for odd negative `Y` only. The inverse
  map [`decorrelate::decorrelate_pair`] recovers `(X, Y)` from
  `(L, R)`. Buffer-at-a-time helpers
  [`decorrelate::reconstruct_block`] /
  [`decorrelate::reconstruct_block_arith_shift`] take pre-allocated
  output slices and surface
  [`Error::ChannelLengthMismatch`] on input/output length disagreement.
  All five entry points are re-exported at the crate root; the four
  pair-level forms are `const fn`.
- `Error::ChannelLengthMismatch { x, y, left, right }` — surfaces a
  caller-side bug where the four slices handed to the block
  reconstructor disagree on length. Carries every length in the
  display message so the diagnostic identifies the mismatch
  unambiguously. The binary `parse` path is statically forbidden from
  emitting this variant; the anti-fuzz harness rejects it explicitly.
- [`header::HeaderPrefix::new`] — `const fn` constructor taking a
  raw decimal-coded version and a typed [`header::CompressionLevel`].
  Pins `header_tail_offset` to [`header::HEADER_PREFIX_LEN`] (8) so
  call sites that build a prefix through the constructor cannot
  accidentally drift the Phase 2 boundary.
- [`header::FILE_EXTENSION`] — `&str` constant carrying the canonical
  lowercase file extension the staged docs pin (`"ape"`, no leading
  dot). Re-exported at the crate root.
- `Default for CompressionLevel` — yields
  [`CompressionLevel::Normal`], the middle profile of the documented
  ascending raw-value gradient. Lets `..Default::default()`
  struct-update construction land on a non-extremal profile.
- [`header::CompressionLevel::as_u16`],
  [`header::CompressionLevel::from_u16`], and
  [`header::CompressionLevel::label`] are now `const fn` — usable in
  `const` contexts (e.g. building static lookup tables).
- [`header::HeaderPrefix::version`],
  [`header::HeaderPrefix::major`], [`header::HeaderPrefix::minor`],
  and [`header::HeaderPrefix::encode_prefix`] are now `const fn` —
  usable in `const` contexts.
- `Hash` derive on [`header::CompressionLevel`] and
  [`header::HeaderPrefix`] — both types can now index `HashMap` /
  `HashSet`. The compression-level Hash is paired with `Eq` such that
  every profile in `CompressionLevel::ALL` dedups into a distinct
  slot; the header-prefix Hash distinguishes any change to
  `version_raw` or `compression_level`.
- `PartialOrd` / `Ord` for [`header::CompressionLevel`] — orders by
  the raw on-wire `u16`, which is the gradient the staged docs print
  the profiles in (`Fast` 1000 → `Insane` 5000). Lets call sites sort
  the type and express "at or above `High`" predicates without
  committing to a Rust-discriminant accident.
- [`header::HeaderPrefix::major`] / [`header::HeaderPrefix::minor`] —
  one-shot accessors for the major / minor components of the decimal
  -coded version field. Equivalent to `self.version().0` /
  `self.version().1` but available so a call site that only needs one
  component skips the tuple destructure.
- `core::fmt::Display` for [`header::CompressionLevel`] — writes the
  wiki narrative's lowercase label followed by the raw decimal value
  in parentheses (e.g. `"normal (2000)"`), so a single line of
  diagnostic output identifies both the named profile and the stored
  field value.
- `core::fmt::Display` for [`header::HeaderPrefix`] — writes a
  single-line summary in the form
  `"MAC v3.92 (raw=3920) normal (2000)"`. Surfaces the raw
  `version_raw` field verbatim so an encoder that wrote a value the
  staged docs do not pin a worked example for is still
  distinguishable from a documented one with the same decomposition.
- [`header::CompressionLevel::ALL`] — `const [CompressionLevel; 5]`
  listing the documented profiles in the order the staged docs print
  them (fast → normal → high → extra high → insane). Call sites can
  iterate the documented set without committing to a particular
  Rust-side discriminant order.
- [`header::CompressionLevel::iter`] — convenience wrapper over `ALL`
  that hands back a copied iterator.
- `From<CompressionLevel> for u16` — forward conversion via the
  standard `From` trait, equivalent to `as_u16` but available as
  `u16::from(level)` / `.into()`-style coercions.
- `TryFrom<u16> for CompressionLevel` — reverse conversion via the
  standard `TryFrom` trait. Returns the existing
  `Error::UnknownCompressionLevel` for values outside the documented
  `{1000, 2000, 3000, 4000, 5000}` set.
- `core::str::FromStr for CompressionLevel` — parse a profile from
  its narrative label. Case-insensitive on the five documented
  labels — "fast", "normal", "high", "extra high", "insane" — and
  trims ASCII whitespace at both ends.
- `Error::UnknownCompressionLabel` — new variant fired by `FromStr`
  when the textual label falls outside the documented set. The
  binary `parse` path is statically forbidden from emitting this
  variant; the anti-fuzz harness rejects it explicitly.

### Tests

- `CompressionLevel::Ord` mirrors the documented ascending gradient:
  the four `<` comparisons across consecutive profiles all hold, and
  sorting an out-of-order array recovers `CompressionLevel::ALL`.
- `CompressionLevel::Hash` produces no collisions across the five
  documented profiles when inserted into a `HashMap`.
- Exhaustive `version()` decomposition: every value in `0..=u16::MAX`
  is fed through `HeaderPrefix::version()` and asserted equal to the
  arithmetic identity `(raw / 1000, (raw % 1000) / 10)`. The
  standalone `major()` / `minor()` accessors are cross-checked
  against the tuple form on every input.
- `HeaderPrefix::Hash` paired with `Eq`: equal twins dedup; differing
  fields (compression-level OR version-raw) produce distinct
  `HashSet` entries.
- Public-API integration tests for `Ord` (sort + `>= High` filter)
  and the `major()` / `minor()` accessors at the crate root.
- Single-byte-mutation coverage of the wiki worked example: every
  one-byte perturbation of the well-formed prefix
  `'MAC ' + 3920 + 2000` (8 × 255 = 2040 inputs) is asserted to
  either parse successfully or return one of `InvalidMagic`,
  `UnknownCompressionLevel`. `Truncated` is never reported for an
  8-byte buffer; neither `UnknownCompressionLabel` (that variant
  belongs to `FromStr`) nor `NotImplemented` ever leak out of `parse`
  (Phase 1 reserves the latter for the per-version tail parser the
  staged docs do not pin). Anti-fuzz harness that runs on every CI
  invocation.
- `CompressionLevel::ALL` is asserted to be ordered (1000 → 5000),
  to have length 5, and to be reachable through `iter()` more than
  once per call without state leakage.
- `TryFrom<u16>` and `From<CompressionLevel> for u16` are
  cross-checked against the inherent `from_u16` / `as_u16` pair on
  every documented profile and on a representative unknown value.
- `FromStr` parses every documented label, accepts mixed case and
  leading/trailing whitespace, rejects undocumented strings (incl.
  the empty string, a whitespace-only string, and the numeric form),
  and round-trips through `Display`'s `"label (raw)"` form.

## [0.0.1](https://github.com/OxideAV/oxideav-ape/releases/tag/v0.0.1) - 2026-05-30

### Other

- Phase 1 bootstrap: 'MAC ' magic + version + compression-level prefix parser
- Initial commit — MIT LICENSE (Karpelès Lab Inc.)

### Added

- **Phase 1 bootstrap** — clean-room scaffold for **Monkey's Audio**
  (`.ape`), per the staged docs at
  `docs/audio/ape/wiki/Monkeys_Audio.wiki`.
- 8-byte file-header prefix parser
  ([`header::HeaderPrefix::parse`]): the `'MAC '` ASCII magic at
  offset 0, the little-endian `u16` version field at offset 4, and
  the little-endian `u16` compression-level field at offset 6.
- [`header::CompressionLevel`] enum covering the five documented
  named profiles (`1000` fast / `2000` normal / `3000` high /
  `4000` extra high / `5000` insane), with `as_u16` / `from_u16` /
  `label` accessors.
- [`header::HeaderPrefix::version`] decomposes the raw decimal-coded
  version into the spec major/minor pair (worked example: `3920`
  → `(3, 92)`).
- [`header::HeaderPrefix::encode_prefix`] emits the 8-byte
  little-endian buffer that round-trips through `parse`.
- [`is_ape_magic`] — O(1) magic probe a container demuxer can use to
  route to this crate without committing to a full prefix parse.
- Crate-local `Error` / `Result` types covering the four Phase 1
  failure modes (`InvalidMagic`, `Truncated`,
  `UnknownCompressionLevel`, `NotImplemented`).
- `registry` cargo feature (default on) gating the future
  `oxideav-core` framework wire-up. `default-features = false`
  yields a standalone build with no framework dependency tree.
- 8 unit tests + 6 integration tests covering the wiki worked
  example, every documented compression level round-trip, truncation
  rejection, wrong-magic rejection, and unknown-level rejection.

### Out of scope for Phase 1

The staged docs describe the codec at the algorithm-sketch level but
do not pin the constants or per-version layouts needed for a
sample-exact decoder. The following are documented Phase 2+ inputs:

- Per-version header-tail layout (sound parameters, frame count,
  seek table, optional embedded WAV header).
- IIR-predictor coefficient tables / per-compression-level filter
  orders.
- Residual-coding `k`-parameter recurrence and its per-version
  initial-state details.
- Range-decoder frequency-table bounds and renormalisation rules.
- Channel-decorrelation reconstruction outside the documented
  `R = X - Y/2`, `L = R + Y` skeleton.
- `register!` framework wire-up and decoder factory.
