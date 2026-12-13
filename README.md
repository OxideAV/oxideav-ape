# oxideav-ape

[![CI](https://github.com/OxideAV/oxideav-ape/actions/workflows/ci.yml/badge.svg)](https://github.com/OxideAV/oxideav-ape/actions/workflows/ci.yml) [![crates.io](https://img.shields.io/crates/v/oxideav-ape.svg)](https://crates.io/crates/oxideav-ape) [![docs.rs](https://docs.rs/oxideav-ape/badge.svg)](https://docs.rs/oxideav-ape) [![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Pure-Rust, clean-room implementation of **Monkey's Audio** (`.ape`),
the lossless audio codec by Matthew T. Ashland distributed at
<http://www.monkeysaudio.com/>: channel decorrelation, a cascade of
adaptive predictors and a range-coded residual, round-tripping integer
PCM exactly.

Decoder and encoder for the 3.99 file format (the one current tools
write), mono to 32 channels, 8 / 16 / 24 / 32-bit, all five compression
levels, with a seekable container demuxer for the `oxideav-core`
registry. The decoder also reads 3.93 – 3.98 files as far as the staged
reference describes them (see "Not supported" for what that is worth).

```rust,no_run
use oxideav_ape::{ApeDecoder, encode_wav, CompressionLevel};

let data = std::fs::read("music.ape").unwrap();
let dec = ApeDecoder::new(&data).unwrap();
// Whole file -> interleaved little-endian PCM, every frame verified
// against its stored CRC.
let pcm = dec.decode_all_bytes().unwrap();

// And back: WAV -> .ape (header + trailing bytes stored verbatim).
let wav = std::fs::read("music.wav").unwrap();
let ape = encode_wav(&wav, CompressionLevel::High).unwrap();
std::fs::write("music.ape", ape).unwrap();
```

## Measured interoperability

Measured on 2026-11-28 against the vendor console tool (`mac` 13.22)
and `ffmpeg` 9.0.1, both run strictly as black boxes; the scripts drive
`examples/apetool` (this crate) and compare bytes.

**The matrix.** 225 WAV sources × 5 compression levels = 1125 cases:

- every bit depth (8 / 16 / 24 / 32) × mono / stereo × six signals
  (digital silence, full-scale noise, DC at the rails, a sine sweep, a
  music-like harmonic mix, a speech-like gated resonator), plus
  identical-channel, one-channel-silent and single-spike inputs;
- sample rates 8, 11.025, 16, 22.05, 32, 48, 88.2, 96, 176.4 and
  192 kHz;
- lengths 0, 1, 2, 3 … 4097 blocks, the frame boundaries of every level
  (73727 / 73728 / 73729, 294911 … 294913, 1179647 … 1179649) and
  multi-frame files with a short final frame;
- 3 to 9, 12, 16, 24, 32 and 33 channels at 8 / 16 / 24 / 32 bits;
- WAVs with an extensible `fmt` chunk and with trailing chunks.

A further 125 single-level streams (1 – 32 channels at 16 bits, 2 – 32 at
8 / 24 / 32 bits, distinct content per channel) map the multichannel
layout.

| direction | before this round | now |
| --- | --- | --- |
| vendor-encoded → this decoder, bit-exact against the source PCM (and the vendor's own decode) | 819 of 1110 | **1090 of 1110** |
| this encoder → vendor verify (`mac -v`: file digest + every frame CRC) | 835 of 835 written (290 shapes refused) | **1095 of 1095 written** (30 shapes refused) |
| this encoder → vendor decode (`mac -d`), byte-identical WAV | 835 of 835 | **1095 of 1095** |
| this encoder → `ffmpeg` decode, bit-exact | 825 of 825 it accepts | **825 of 825 it accepts** |
| layout corpus (1 – 32 channels × 4 depths), vendor → this decoder | — | **123 of 125** |

Reading the table:

- The vendor tool wrote 1110 of the 1125 cases; it refuses 0-sample
  input and 33 channels.
- The 20 vendor files this crate does not decode are the 7-channel
  16-bit and 24-bit streams with content, and **the vendor tool cannot
  decode them either** (`mac -d` fails on its own output; `mac -v`
  passes). This crate refuses to *write* that shape (25 cases) and 33
  channels (5 cases), and decodes a 7-channel 16 / 24-bit frame only
  when its stored CRC agrees with the unpaired reading (digital silence
  does). Seven channels at 8 and 32 bits are fine in both tools. The two
  layout-corpus misses are the same shape.
- `ffmpeg` decodes mono and stereo at 8 / 16 / 24 bits; it does not
  open the other 270 cases from either encoder, so they are not counted
  for it.
- "Before this round" failed on shape, not on arithmetic: more than two
  channels, 32-bit samples, and the 1179648-block frames the vendor
  tool writes at level 5000.

Seeking through the registry demuxer is checked in `tests/demux_seek.rs`
for 16 / 24 / 32-bit, stereo and 6-channel streams: every frame edge,
its neighbours and a pseudo-random spread of blocks, compared against
the whole-file decode from the target block to the end.

What is **not** covered by any measurement: files written by tools older
than 3.99 (the vendor tool writes 3.99 only, and no older file is
available to this crate's tests), and tag blocks (see below).

Tool-free pins of all this live in `tests/interop_shapes.rs`: 16 small
vendor streams checked against the digest of their source PCM, and the
digests of 16 files this encoder writes — the exact files the vendor
tool verified and decoded.

## Not supported

- **Files older than 3.99 are unverified, and below 3.93 undecoded.**
  The header of every version parses. For 3.93 – 3.98 the decoder
  implements the staged description of the older entropy path, filter
  adaptation rule and predictor form, but those have only ever been
  exercised against streams this crate synthesised itself; the staged
  conformance record reports that a genuine 3.94 stream fails its frame
  CRC here. Below 3.93 nothing is decoded (`Error::NotImplemented`; the
  demuxer refuses the file).
- **Seven channels at 16 or 24 bits** — no reference exists (above).
- **Tags.** Bytes before the `'MAC '` magic (an ID3v2 block) and after
  the audio data (APEv2 / ID3v1) are skipped; nothing is read from
  them, and the demuxer reports no metadata. The encoder can append a
  caller-supplied tag blob verbatim. The tag layouts are not in the
  staged material.
- **The encoder writes 3.99 only**, with one WAV-style header blob; it
  always uses 73728 blocks per frame unless told otherwise (the vendor
  tool uses larger frames at levels 4000 and 5000 — both read both).
- Float PCM, and WAV input that is not integer PCM.

## Hostile input

Parsing and decoding untrusted bytes returns an error or audio, never a
panic, and identically in debug and release builds:

- `FileInfo::parse` validates every header-declared quantity (lengths
  and offsets with checked arithmetic, sample rate, channel count, bit
  depth, frame geometry, a strictly increasing seek table anchored at
  the frame data) and every accessor on the result is total.
- A frame is refused before anything is sized by it when its block
  count is more than the bytes present could code.
- A frame flagged silent carries no payload, so a few bytes legitimately
  stand for megabytes of audio. `ApeDecoder` therefore holds the PCM one
  call may produce to an **output limit**, by default 64 MiB plus 4096
  bytes per input byte — far above what real audio reaches. A file that
  really is long stretches of digital silence can exceed it:
  `with_output_limit(u64::MAX)` lifts it for trusted input. The registry
  decoder honours `DecoderLimits::max_alloc_bytes_per_frame`.
- `fuzz/` holds four cargo-fuzz targets (header parse, arbitrary bytes
  through every decode entry point, a valid stream with mutated frames,
  encode → decode round trip), built with overflow checks and debug
  assertions; a workflow runs them daily. The whole test suite also
  passes in release with overflow checks on.

## Through the `oxideav-core` registry

With the default `registry` feature the crate registers codec id `ape`
(decoder + encoder, `'MAC '` payload magic) and container `ape`
(demuxer, muxer, probe, `.ape` extension).

- **Demuxer**: one packet per APE frame, read from the file by
  seek-table position without loading it whole. `pts` is the frame's
  first block in a `1 / sample_rate` time base; every packet is a key
  frame (frames are independent). `seek_to` lands on the frame holding
  the requested block and returns that frame's first block — drop
  `target - returned` decoded blocks to be sample-exact.
- **Decoder**: fed by that demuxer it decodes one frame per packet; fed
  the bytes of a whole `.ape` file in one or more packets (the
  payload-magic route) it parses the file itself. Output is interleaved
  little-endian `U8` / `S16` / `S24` / `S32`, each frame checked against
  its stored CRC. It reports `output_params`.
- **Encoder**: interleaved PCM frames in, one packet holding the
  finished file out after `flush` (the header stores the frame count,
  seek table and digest). Options: `compression_level` (`fast` …
  `insane` or `1000` … `5000`) and `blocks_per_frame`, bare or under
  `ape.`; keys under another container's namespace are ignored.
- **Muxer**: writes that packet.

## Performance

`cargo bench --bench throughput` — 10 s of a synthetic music-like
44.1 kHz stereo signal, best of three, single thread, Apple M-series,
in multiples of real time (before → after this round's work):

| level | 16-bit encode | 16-bit decode | 24-bit encode | 24-bit decode |
| ---: | ---: | ---: | ---: | ---: |
| 1000 | 327 → **514** | 275 → **479** | 261 → **429** | 239 → **433** |
| 2000 | 222 → **361** | 198 → **351** | 189 → **317** | 181 → **333** |
| 3000 | 172 → **341** | 164 → **348** | 150 → **303** | 146 → **322** |
| 4000 | 111 → **233** | 113 → **239** | 102 → **214** | 108 → **230** |
| 5000 | 60 → **106** | 63 → **108** | 57 → **102** | 61 → **106** |

Encoding and decoding are serial; a file's frames are independent, so a
caller that wants threads can decode frames (or demuxed packets) in
parallel.

## Building blocks

The sections below document the internal layers, most of which are
`#[doc(hidden)]` public modules kept for testing and experimentation.

**Phase 1** lands the 8-byte file-header prefix the staged docs at
`docs/audio/ape/wiki/Monkeys_Audio.wiki` pin:

| offset | size | field                                                     |
|-------:|-----:|-----------------------------------------------------------|
| `0x00` |    4 | `'MAC '` ASCII magic                                      |
| `0x04` |    2 | `version` (little-endian `u16`; worked example: `3920` = v3.92) |
| `0x06` |    2 | `compression_level` (little-endian `u16`)                 |

The five documented compression-level profiles (per the wiki
§"Compression levels"):

| raw value | profile      |
|----------:|--------------|
|    `1000` | `Fast`       |
|    `2000` | `Normal`     |
|    `3000` | `High`       |
|    `4000` | `ExtraHigh`  |
|    `5000` | `Insane`     |

## Quick example

```rust
use oxideav_ape::header::{CompressionLevel, HeaderPrefix};

// 'MAC ' + 3920 (v3.92, the wiki's worked example) + 2000 (normal).
let bytes = [b'M', b'A', b'C', b' ', 0x50, 0x0F, 0xD0, 0x07];
let h = HeaderPrefix::parse(&bytes).unwrap();
assert_eq!(h.version(), (3, 92));
assert_eq!(h.compression_level, CompressionLevel::Normal);
// Phase 2+ picks up at this offset:
assert_eq!(h.header_tail_offset, 8);
// One-line diagnostic via the `Display` impl:
assert_eq!(format!("{h}"), "MAC v3.92 (raw=3920) normal (2000)");
```

The compression-level field also exposes the standard conversion
traits — `u16::from(level)` for forward conversion,
`CompressionLevel::try_from(raw)` for reverse, and
`"normal".parse::<CompressionLevel>()` for the narrative label form.
`CompressionLevel::ALL` is a `const` array carrying every documented
profile in the order the staged docs print them, for call sites that
need to walk the documented set.

`CompressionLevel` derives `Hash` and implements `Ord` / `PartialOrd`
ordered by the raw on-wire `u16` (the gradient the staged docs list
the profiles in: `Fast < Normal < High < ExtraHigh < Insane`). This
makes "is the encoder at or above the `High` profile" queries
expressible at a sort + filter, and lets the type index `HashMap` /
`HashSet`. `HeaderPrefix` derives `Hash` for the same reason. The
parsed prefix also exposes `major()` / `minor()` accessors alongside
the `version()` tuple form so a call site that only needs one
component skips the tuple destructure.

`CompressionLevel` also implements `Default` — yielding `Normal`, the
middle profile of the documented ascending gradient — so
`..Default::default()` struct-update construction lands on a
non-extremal profile.

`CompressionLevel::{as_u16, from_u16, label}` and
`HeaderPrefix::{new, version, major, minor, encode_prefix}` are all
`const fn`, so a call site can build a well-formed prefix at compile
time:

```rust
use oxideav_ape::{CompressionLevel, HeaderPrefix};

const WORKED_EXAMPLE: HeaderPrefix = HeaderPrefix::new(3920, CompressionLevel::Normal);
const ENCODED: [u8; 8] = WORKED_EXAMPLE.encode_prefix();
assert_eq!(ENCODED, [b'M', b'A', b'C', b' ', 0x50, 0x0F, 0xD0, 0x07]);
```

The crate also re-exports `FILE_EXTENSION = "ape"` (the canonical
lowercase extension the staged docs pin, without the leading dot) so
a container demuxer can match on it without re-keying the literal at
every call site.

## Stereo channel-decorrelation reconstructor

The wiki §"Channel Correlation" pins exactly one closed form for
recovering the original `(L, R)` pair from the encoder's decorrelated
`(X, Y)` pair:

```text
  R = X - Y / 2
  L = R + Y
```

The crate exposes this as a standalone primitive (no constants, no
state, no per-version branching), since the closed form is the only
algebra the staged docs commit to for the channel-decorrelation
layer. Two spellings are exposed side-by-side because the staged
docs do not disambiguate between Rust integer division (rounds
toward zero) and an arithmetic right shift (rounds toward `-∞`):

```rust
use oxideav_ape::{reconstruct_pair, reconstruct_pair_arith_shift, decorrelate_pair};

// Closed form with `Y / 2` (Rust integer division).
let (left, right) = reconstruct_pair(10, 4);
assert_eq!((left, right), (12, 8));

// Closed form with `Y >> 1` (arithmetic right shift); the two
// spellings agree for even Y and disagree for odd negative Y only.
let (l, r) = reconstruct_pair_arith_shift(10, 4);
assert_eq!((l, r), (12, 8));

// The inverse map — recover `(X, Y)` from `(L, R)`.
let (x, y) = decorrelate_pair(12, 8);
assert_eq!((x, y), (10, 4));
```

`reconstruct_block` / `reconstruct_block_arith_shift` are the
buffer-at-a-time variants and surface
`Error::ChannelLengthMismatch` if the four slices disagree on length.
All four pair-level entry points are `const fn`.

## Adaptive IIR-predictor step

The wiki §"IIR Filtering" pins a per-value recurrence for the adaptive
integer predictor: a prediction dot product `t` over the last `order`
samples, a sign-of-input adaptation of the coefficient vector `par[]`,
and `out = in + t`:

```rust
use oxideav_ape::{predict_step, predict_dot, adapt_sign};

let history = [1i32, 0, -1];
let adapt_ref = [2i32, 2, 2];
let mut par = [3i32, 4, 5];
// t = 1*3 + 0*4 + (-1)*5 = -2; in = 9 -> out = 7.
let out = predict_step(9, &history, &adapt_ref, &mut par).unwrap();
assert_eq!(out, 7);
// in > 0 -> par += adapt_ref (read AFTER the prediction).
assert_eq!(par, [5, 6, 7]);
```

`predict_step_self_ref` is the reading where the snapshot's `delta[i]`
adaptation window aliases the `delta[-order + i]` prediction window;
`predict_dot` exposes the dot product alone and `adapt_sign` the
`-1 / 0 / +1` branch selector. The prediction is read from `par[]`
**before** the sign adaptation mutates it, matching the snapshot's
statement order. A history/coefficient order disagreement surfaces
`Error::PredictorOrderMismatch`.

The wiki's trailing "correct delta[] array - different for many
versions" line is the one part of the recurrence the wiki declines to
pin, so this step primitive leaves the `delta[]` history window to
the caller. The format reference's §6 has since pinned the actual
per-version rule and the full stage composition — the concrete
implementation lives in the `nn_filter` / `predict` / `pcm` modules
(see "Predictor chain" below); this wiki-level primitive remains as
the documented closed form it transcribes.

## Range-coder residual frequency model

The wiki §"Residual Coding" pins that each residual is split into a low
part and a high part, "coding each part separately with range coder".
The clean-room extractor staged the exact cumulative symbol-frequency
table the high part is range-coded against, under
`docs/audio/ape-cleanroom/tables/`, in two version-split variants. The
crate loads both via `include_str!` + a `const` CSV parser (no numeric
literal retyped) and exposes the lookups the table shape itself
dictates:

```rust
use oxideav_ape::{counts_for_version, symbol_interval, symbol_for_cum_freq,
                  MODEL_ELEMENTS, RANGE_TOTAL_WIDTH};

// file_version < 3990 uses one model, >= 3990 the other.
let counts = counts_for_version(3920);
// Symbol 0 occupies the cumulative-frequency interval [0, 14824).
assert_eq!(symbol_interval(counts, 0), Some((0, 14824)));
// The inverse: a code value in that interval decodes back to symbol 0.
assert_eq!(symbol_for_cum_freq(counts, 14823), 0);
// The model has 64 symbols whose widths sum to the total range 65536.
assert_eq!(MODEL_ELEMENTS, 64);
assert_eq!(RANGE_TOTAL_WIDTH, 65536);
```

`COUNTS_LE3980` / `COUNTS_GE3990` are the two cumulative tables;
`FREQ_MODEL_VERSION_SPLIT` (3990) is the selector boundary; the
`powers_of_two_minus_one` bit-reader mask table is exposed as
`POWERS_OF_TWO_MINUS_ONE`.

The extractor also staged the **per-symbol frequency widths** as a
second, independently-transcribed table (`freqs_le3980.csv` /
`freqs_ge3990.csv`, drawn from a different array in the reference than
the cumulative `counts_*`). The crate ships both — `FREQS_LE3980` /
`FREQS_GE3990`, with `freqs_for_version` and `symbol_width(freqs, s)`
giving the encoder-direction width without a subtraction. Carrying the
two tables independently lets a unit test **assert they agree**
(`freqs[s] == counts[s + 1] - counts[s]` for all 64 symbols, both
version variants), a provenance cross-check the derived widths could
not provide.

The range decoder's renormalisation / byte-input **state machine** is
not pinned by these tables alone — it is pinned by the staged format
reference §2 and implemented in the `range_coder` / `entropy` modules
(see "Range decoder + residual entropy codec" below); the tables here
are the frequency model those modules decode against.

## Adaptive-filter cascade configuration

The wiki §"General Details" pins that audio data applies "1-3 IIR
filters of different order". The extractor staged the exact
`(order, shift)` pairs per compression level
(`tables/filter_config.csv`); the crate loads them via `include_str!`
and exposes `cascade_for_level`:

```rust
use oxideav_ape::{cascade_for_level, CompressionLevel};

// Fast runs no adaptive filter (order 0).
assert_eq!(cascade_for_level(CompressionLevel::Fast)[0].order, 0);
// Insane is a three-stage cascade: order 1280 (=1024+256), then 256, 16.
let insane = cascade_for_level(CompressionLevel::Insane);
assert_eq!(insane.len(), 3);
assert_eq!(insane[0].order, 1280);
```

`FilterCascade` is a fixed-capacity, no-alloc view over the same pinned
`(order, shift)` data — the form a decode path uses to read the cascade
and the aggregate quantities derived from it (total tap count, widest
stage) without a heap allocation. It is a pure reshaping of the staged
`filter_config.csv`; it introduces no control flow for *running* the
stages, which the staged tables do not pin.

```rust
use oxideav_ape::{FilterCascade, CompressionLevel, MAX_CASCADE_DEPTH};

let insane = FilterCascade::for_level(CompressionLevel::Insane);
assert_eq!(insane.len(), 3);
// Total prediction taps across all stages: 1280 + 256 + 16.
assert_eq!(insane.total_order(), 1552);
// The widest single stage — the lead 1280-tap filter.
assert_eq!(insane.max_order(), 1280);
// Fast carries one order-0 stage: present, but no adaptive filtering.
assert!(FilterCascade::for_level(CompressionLevel::Fast).is_empty());
assert_eq!(MAX_CASCADE_DEPTH, 3);
```

## Buffer stage runner + cascade walk (policy-injected)

The wiki §"General Decoding Process" pins that the decoder must "apply
all IIR filters onto values" per unpacked array. The `cascade` module
walks the pinned per-value recurrence over a whole buffer
(`filter_stage_decode` / `filter_stage_encode`) and chains the 1-3
pinned per-level stages (`cascade_decode` / `cascade_encode`), with
`StageState` owning each stage's sliding window + `par[]`. The two
parts the staged docs decline to pin are **injected, not guessed**:

- the per-version `delta[]` maintenance is a
  `policy(residual, filtered)` closure whose return advances the
  window — both directions hand the policy the identical pair, so
  encode/decode round-trips exactly (buffer, window, and `par[]`
  trajectory) for *any* policy;
- the staged per-stage `shift`'s position in the recurrence is not
  consumed (the wiki recurrence carries no shift), and the cascade's
  absolute stage orientation is unpinned, so the two directions are
  defined as mutual inverses (encode ascending `filter_index`, decode
  descending).

```rust
use oxideav_ape::{cascade_decode, cascade_encode, CompressionLevel,
                  FilterCascade, StageState};

let cascade = FilterCascade::for_level(CompressionLevel::High);
let mut enc = StageState::for_cascade(&cascade);
let mut dec = StageState::for_cascade(&cascade);
let mut buf = vec![100i32, -50, 25, 0, 7];
let orig = buf.clone();
// Any policy round-trips; the raw residual is the most literal reading.
cascade_encode(&mut buf, &mut enc, |_stage, r, _f| r).unwrap();
cascade_decode(&mut buf, &mut dec, |_stage, r, _f| r).unwrap();
assert_eq!(buf, orig);
```

## Frame pipeline (§"General Decoding Process")

`decode_frame` wires the pinned stage ordering verbatim — unpack every
channel's delta array (channel 0, then 1), apply the caller's filter
walk per array, then (stereo only) reconstruct `(L, R)` from the
filtered `(X, Y)` pair. The unpinned entropy layer (range-decoder
state machine + `k`-parameter recurrence) enters as the `DeltaSource`
trait boundary, with `DeltaSink` + `encode_frame` as the encoder
mirror, so the later phase that pins the coder plugs in without
reshaping the frame walk. `FrameChannels` carries the wiki's
mono/stereo distinction; `CorrelationRounding` carries the documented
`Y/2`-vs-`Y>>1` ambiguity (each spelling pairs losslessly with its own
inverse — `decorrelate_pair_arith_shift` completes the pair). The
crate fixes **array 0 = X, array 1 = Y** as a local convention pending
spec. End-to-end PCM round-trips are tested across all five pinned
level cascades × both roundings, including cross-frame filter-state
carry.

## Stream configuration (version/level dispatch)

`StreamConfig` performs the two dispatches the staged material pins,
once, from one parsed header prefix: the frequency-model version split
(`< 3990` vs `>= 3990`) and the per-level filter cascade.

```rust
use oxideav_ape::StreamConfig;

// 'MAC ' + 3920 (v3.92) + 2000 (normal).
let cfg = StreamConfig::from_bytes(b"MAC \x50\x0F\xD0\x07").unwrap();
assert!(!cfg.uses_ge3990_model()); // 3920 < 3990 -> older model
assert_eq!(cfg.cascade().len(), 1); // normal: one order-16 stage
assert_eq!(cfg.counts()[64], 65536); // version-selected counts table
```

## Range decoder + residual entropy codec

The staged `docs/audio/ape/format-reference.md` §2 pins the carryless
byte-oriented range coder end-to-end, and the `range_coder` +
`entropy` modules implement it: the §2.1 constants
(`TOP_VALUE`/`BOTTOM_VALUE`/`SHIFT_BITS`/`EXTRA_BITS`), the §2.2
word-addressed byte input, the §2.3 renormalisation with the 9-bit
carry window (`(buffer >> 1) & 0xFF`), the §2.4 decode primitives, the
§2.5 overflow-symbol lookup against the version-split frequency
models, the §2.6 `>= 3990` pivot/overflow decode (with the
16-bit-ceiling two-division base split), the §2.7 `< 3990`
adaptive-`k` decode (with the 3910 wide-`k` split and the 5-bit
escape), the §2.8 `KSum` recurrence + `K_SUM_MIN_BOUNDARY` ladder, and
the §2.9 signed unfold. Crate-derived encoder mirrors
(`RangeEncoder` / `ResidualEncoder`) exercise every branch in
round-trip tests across all version boundaries.

```rust
use oxideav_ape::entropy::{EntropyInit, ResidualDecoder, ResidualEncoder};

let init = EntropyInit { k: 10, ksum: 16384 };
let mut enc = ResidualEncoder::new(3990, init);
for r in [0i32, -5, 1234, -100_000] {
    enc.encode_residual(r).unwrap();
}
let bytes = enc.finish();
let mut dec = ResidualDecoder::new(&bytes, 3990, init);
assert_eq!(dec.decode_residual().unwrap(), 0);
assert_eq!(dec.decode_residual().unwrap(), -5);
assert_eq!(dec.decode_residual().unwrap(), 1234);
assert_eq!(dec.decode_residual().unwrap(), -100_000);
```

## Per-version header/tail extraction

`file_header::FileInfo::parse` walks both header eras the staged
reference pins: the `>= 3980` descriptor + header split (alignment
gap, forward-compat length skips, 64-bit frame-data count, MD5, seek
table, stored WAV header blob) and the `< 3980` flat header with the
pinned inline tail order (peak level → seek-element count → WAV blob →
seek byte table → the `<= 3800` seek *bit* table), plus the §1.4
blocks-per-frame derivation, the §1.6 flag-derived bits-per-sample,
and the §1.7 derived quantities. A junk prefix (e.g. a leading ID3v2
tag) is scanned past and recorded.

## Vendor frame layer + whole-file decoder

`frame` + `decoder` turn seek-table entries into decoded frames. The
staged reference marks frame priming and per-frame state reset as GAPs,
so this layer was established **black-box** against reference-binary
(v13.18) encoded files and is validated bit-exact by the committed
fixtures: the whole audio region is one bit array of 32-bit words
loaded little-endian and consumed MSB-first; each frame starts at its
seek offset with a CRC/flags prologue read through that array
(`crc32(frame PCM) >> 1`, bit 31 = flags present; silence +
pseudo-stereo bits), one structural pad byte, then the coder primes
and decodes with per-frame per-channel `KSum = 16384` — stereo frames
interleave the two arrays per sample with independent running states.

```rust,no_run
use oxideav_ape::decoder::{ApeDecoder, FrameDecode};

let data = std::fs::read("music.ape").unwrap();
let dec = ApeDecoder::new(&data).unwrap();
for i in 0..dec.frame_count() {
    match dec.decode_frame(i).unwrap() {
        FrameDecode::Pcm(channels) => { /* exact PCM, one array per channel */ }
        FrameDecode::Residuals(out) => { /* pre-3930 files only (§6.2 unpinned) */ }
        _ => continue, // Future frame representations.
    }
}
// Or per frame with CRC verification / whole-file:
let frame0 = dec.decode_frame_bytes(0).unwrap();
let whole = dec.decode_all_bytes().unwrap();
```

`FrameDeltaSource` adapts a decoded frame onto the pipeline's
`DeltaSource` boundary, so the pinned §"General Decoding Process" walk
runs over real entropy output.

## Predictor chain (format reference §6)

The staged §6 chapters pin the complete pass between entropy output
and PCM, and three modules implement it:

- **`nn_filter`** — the §6.5 adaptive FIR stage: 16-bit weight vector
  and rolling input/`delta[]` buffers (window 512 + order), the
  32-bit wrapping dot product, the pre-output sign-sign weight update
  (a negative input **adds** the per-tap step), the half-LSB rounding
  constant before the per-stage shift (the only rounding constant in
  the chain), the saturated `i16` history narrow, and the §6.6
  per-version `delta[]` rule — era A (`>= 3980`): magnitudes 32/16/8
  gated by a truncating running average with lag-{1,2,8} decays;
  era B (`< 3980`): magnitude 4 with lag-{4,8} decays.
- **`predict`** — the §6.3 composition (FIR stages applied in
  **reverse construction order**, then the integer offset predictor,
  then the scaled first-order stage): `OffsetPredictor3950` (§6.7.1 —
  4-tap own-history arm seeded `360/317/-109/98` plus a 5-tap
  cross-channel arm entering at half weight, fixed `>> 10`, unit-step
  sign-sign adaptation), `OffsetPredictor3930` (§6.7.2 — one arm,
  fixed `>> 9`, order-1 stage folded in), `FirstOrderFilter` (§6.8
  `state = v + ((state * 31) >> 5)`), and `ArrayPredictor` carrying
  the §6.2 version dispatch plus the §6.4 level-5000 quirk (insane
  files construct their filters with the fixed version 3990, so a
  3950–3979 level-5000 stream still runs the era-A rule).
- **`pcm`** — the §6.1 per-block walk (a `>= 3950` stereo frame codes
  Y first with the previous block's X as its cross term, then X with
  this block's Y; 3930–3949 codes X first with no cross term), the
  §6.9 decorrelation orientation (`s0 = X - Y/2` with **truncating**
  division, `s1 = s0 + Y`; X is the average-type array), and the
  §6.9 per-bit-depth reassembly (8-bit stores `value + 128`, 16-bit
  LE `i16`, 24-bit three LE bytes).

Every stage also ships a crate-derived encode mirror
(`ArrayPredictor::encode`, `pcm_to_coded_arrays`, the `NnFilter` /
offset-predictor `*_encode` steps) holding state trajectories
identical to the decode direction — these exist to round-trip-validate
the branches no vendor fixture reaches and are exercised by
whole-file synthetic streams in `tests/synthetic_roundtrip.rs`.

## Encoder (PCM → `.ape`)

The `encoder` + `writer` + `md5` modules produce complete 3.99 files.
Every stage is the inverse of a decode step — the decoder is the
oracle — run in reverse order: §4.2 frame flags (per-channel silence,
pseudo-stereo; mono and stereo only), §6.9 decorrelation (`Y = s1 - s0`,
`X = s0 + Y/2`, truncating), the §6 predictor chain mirrors with the
§6.1 cross terms, the §2.6 residual entropy encoder over the §4.4
per-block interleave (per-frame `k = 10, KSum = 16384`), the §4.2/§4.3
prologue + structural pad, the §4.1 LE-word audio-region layout, and the
§1 container (descriptor, header, seek table, WAV-header / terminating
blob pass-through, and the §1.8 `cFileMD5` from a self-contained RFC
1321 module). Input may arrive in any chunking; the output does not
depend on it.

```rust
use oxideav_ape::{encode_pcm, ApeDecoder, CompressionLevel, EncoderConfig};

let pcm = vec![vec![0i32, 1000, -1000, 32767, -32768]]; // mono i16 range
let cfg = EncoderConfig::new(CompressionLevel::Insane, 1, 44100, 16);
let file = encode_pcm(cfg, &pcm).unwrap();
// The decoder is the oracle: byte-exact recovery, CRCs verified.
let dec = ApeDecoder::new(&file).unwrap();
assert_eq!(dec.decode_all_bytes().unwrap().len(), 10);
```

`ApeEncoder` is the streaming form (`push_samples` /
`push_interleaved_bytes` → `finish`); `encode_wav` splits a RIFF/WAVE
file and stores its header and trailing bytes verbatim (the §1.1 blob
pass-through); a trailing tag blob can be appended verbatim via
`EncoderConfig::trailing_tag`. `writer::FileLayout` reproduces the
r210 vendor fixtures byte-for-byte from parsed fields, `cFileMD5`
included.

Compressed size tracks the vendor tool's: on the same input at the same
level and frame size the two differ by the coder's final flush bytes
per frame.

### Layouts outside the staged reference

Two stream shapes are implemented from the vendor tool's observable
behaviour alone — each rule was fitted until every frame's stored CRC
and the source PCM agreed across the matrix above, and is documented at
its use site:

- **Three or more channels** (`pcm::multichannel_pairs`): one coded
  array per channel, interleaved per block, each through its own
  mono-form predictor chain with no cross term. At 16 and 24 bits some
  pairs carry the §6.9 average / difference transform — channels (0,1)
  and (2,3) of four, (0,1) and (4,5) of six, (0,1), (4,5) and (6,7) of
  eight to thirty-two; three and five channels pair nothing. At 8 and
  32 bits nothing is paired. No multichannel frame in the measured set
  carries a flags word, so a flagged one is refused.
- **32-bit samples**: the folded entropy value is 64 bits wide against a
  32-bit wrapping `KSum`; the predictor runs on 64-bit values, with
  16-bit saturated filter history, 32-bit filter weights, a 64-bit dot
  product and running average, and sign extractions that read bit 31 of
  the value; the stereo transform wraps in 32 bits.

## Scalar constants + pinned closed forms

The clean-room extractor staged a `scalars.csv` table of scalar
functional constants alongside the frequency model
(`docs/audio/ape-cleanroom/tables/scalars.csv`). The crate loads it
byte-for-byte via `include_str!` + a `const` name-keyed reader (no
numeric literal retyped) and exposes all seven pinned scalars as named
constants, plus the two closed forms the scalar `role` text spells out
verbatim — the **stage-1 order-1 integer prediction**
`x * stage1_filter_weight >> stage1_filter_shift` (`x * 31 >> 5`) and
the `>= 3990` value-decode **`KSum` pivot** `max(ksum / 32, 1)`:

```rust
use oxideav_ape::{ksum_pivot, stage1_predict, STAGE1_FILTER_WEIGHT, STAGE1_FILTER_SHIFT};

// 64 * 31 = 1984; 1984 >> 5 = 62.
assert_eq!(stage1_predict(64), 62);
assert_eq!(stage1_predict(64), (64 * STAGE1_FILTER_WEIGHT) >> STAGE1_FILTER_SHIFT);
// Arithmetic (floor) shift: -31 >> 5 = -1, not 0.
assert_eq!(stage1_predict(-1), -1);
// KSum pivot: max(ksum / 32, 1) — floored at 1, so always divisible-by.
assert_eq!(ksum_pivot(0), 1);
assert_eq!(ksum_pivot(96), 3);
```

The cleanroom workspace lists the stage-1 order-1 predictor as
in-scope; it is a stateless closed form — no per-version branching, no
`delta[]` history — distinct from the adaptive cascade recurrence. The
multiply is widened to `i64` so a full-`i32` input cannot overflow the
intermediate before the arithmetic right shift narrows it back, and the
function is `const fn`.

The full scalar set is `MODEL_ELEMENTS = 64`,
`RANGE_OVERFLOW_TOTAL_WIDTH = 65536`, `RANGE_OVERFLOW_SHIFT = 16`,
`KSUM_PIVOT_DIVISOR = 32`, `STAGE1_FILTER_WEIGHT = 31`,
`STAGE1_FILTER_SHIFT = 5`, `PREDICTOR_HISTORY_SEED = 317`. The first
three cross-check (via a unit test) against the `freq_model` module's
independently-sourced copies. `PREDICTOR_HISTORY_SEED` is surfaced as
data only — the per-version adaptation-window seeding it feeds is
narrative the staged tables do not pin. The `KSum` recurrence *around*
`ksum_pivot` (accumulation across decoded values; the pivot-driven
split into range-coded parts) is likewise unpinned, so only the pivot's
own closed form is wired.

## Crate features

| Feature    | Default | Effect                                                                 |
|------------|:-------:|------------------------------------------------------------------------|
| `registry` | yes     | Pulls in `oxideav-core` and registers the codec (decoder + encoder, payload magic) and the container (demuxer, muxer, probe). |

`default-features = false` gives a standalone build — the whole decoder
and encoder (`ApeDecoder`, `ApeEncoder`, `FileInfo`, …) with no
framework dependency; only the registry adapters and the container
module are left out.

## Clean-room wall

Sources consulted: the staged format reference at
`docs/audio/ape/format-reference.md` (range coder, header / tail, and
the §6 predictor / `delta[]` / entropy-state chapters, with provenance
under `docs/audio/ape/provenance/`), the fixture notes under
`docs/audio/ape/fixtures/`, the workspace-local mirror at
`docs/audio/ape/wiki/Monkeys_Audio.wiki` (a verbatim CC-BY-SA
multimedia.cx behavioural snapshot fetched 2026-05-06), and the
extractor's functional-data tables under
`docs/audio/ape-cleanroom/tables/` (`counts_le3980`, `counts_ge3990`,
`freqs_le3980`, `freqs_ge3990`, `powers_of_two_minus_one`,
`filter_config`, and `scalars`). The CSV tables this crate ships under
`src/tables/` are byte-for-byte copies of those extractor files (plus
`ksum_min_boundary.csv`, transcribed from the staged format reference);
the §6 constants are transcribed from the format reference with section
citations at every use site. No implementation source of any kind was
consulted, quoted, paraphrased or used as a cross-check.

Black-box tools: the vendor console binary (v13.18 for the first
fixtures, v13.22 since) through its compress / decompress / verify
modes, and `ffmpeg` as a second decoder — both invoked as opaque
programs over engineered PCM. Everything the staged reference does not
describe (the frame layout facts it marks as measured, and the
multichannel and 32-bit layouts above) was established that way, with
the streams' own stored CRCs as the fitness test. The MD5 module
implements the public RFC 1321 algorithm from its specification.

## License

MIT © 2026 Karpelès Lab Inc.
