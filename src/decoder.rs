//! Whole-file decoder facade: header/tail parse
//! ([`crate::file_header`]) plus seek-table frame slicing plus the
//! vendor frame entropy layer ([`crate::frame`]) plus the staged §6
//! predictor chain ([`crate::predict`] via [`crate::pcm`]).
//!
//! With the format reference's §6 staging the pipeline is complete for
//! files of version 3930 and above: [`ApeDecoder::decode_frame`]
//! returns the frame's **exact PCM** (validated byte-exact against the
//! vendor-encoded fixture corpus, each frame's stored CRC agreeing),
//! [`ApeDecoder::decode_frame_bytes`] additionally assembles the
//! stored interleaved byte order and **verifies the stored CRC**, and
//! [`ApeDecoder::decode_all_bytes`] walks every frame into one PCM
//! byte stream. Files below version 3930 sit outside the staged
//! predictor material (§6.2); for those `decode_frame` still returns
//! the entropy layer's residual arrays rather than guessing.

use crate::error::{Error, Result};
use crate::file_header::FileInfo;
use crate::frame::{
    FramePrologue, FrameResiduals, decode_frame_residuals, decode_frame_residuals_wide,
    silent_frame_prologue,
};
use crate::pcm::{frame_pcm_at_depth, frame_pcm_wide, interleave_pcm_bytes};
use crate::pipeline::DeltaSource;
use crate::range_coder::BitInput;

/// One frame's decode outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum FrameDecode {
    /// The frame's exact PCM, one array per channel.
    Pcm(Vec<Vec<i32>>),
    /// The entropy-layer residual arrays (one per **coded** array; a
    /// pseudo-stereo frame codes a single shared array) — returned
    /// only for pre-3930 files, whose predictor pass is outside the
    /// staged material (§6.2).
    Residuals(FrameResiduals),
}

/// Whole-file decoder over a borrowed file buffer.
#[derive(Debug, Clone)]
pub struct ApeDecoder<'a> {
    data: &'a [u8],
    info: FileInfo,
    output_limit: u64,
}

/// Fixed part of the default output limit (see
/// [`ApeDecoder::with_output_limit`]).
pub const DEFAULT_OUTPUT_LIMIT_BASE: u64 = 64 << 20;

/// Per-input-byte part of the default output limit.
pub const DEFAULT_OUTPUT_LIMIT_PER_INPUT_BYTE: u64 = 4096;

/// The default output limit for an input of `input_len` bytes.
fn default_output_limit(input_len: usize) -> u64 {
    (input_len as u64)
        .saturating_mul(DEFAULT_OUTPUT_LIMIT_PER_INPUT_BYTE)
        .saturating_add(DEFAULT_OUTPUT_LIMIT_BASE)
}

impl<'a> ApeDecoder<'a> {
    /// Parse the header/tail layout and bind the decoder to `data`
    /// (the whole file, junk prefix and trailing tag included).
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let info = FileInfo::parse(data)?;
        Ok(ApeDecoder {
            data,
            info,
            output_limit: default_output_limit(data.len()),
        })
    }

    /// Set the largest amount of decoded PCM, in bytes, a single call
    /// may produce — one frame for the per-frame methods, the whole
    /// stream for [`Self::decode_all_bytes`]. A call that would exceed
    /// it returns [`Error::LimitExceeded`] before allocating.
    ///
    /// The format lets a handful of bytes stand for megabytes of
    /// audio (a frame flagged silent carries no payload), so a header
    /// alone cannot be trusted to size an allocation. The default
    /// limit is therefore tied to the input: 64 MiB plus 4096 bytes
    /// per input byte — far above anything real audio reaches, yet
    /// finite for a hostile header. A file that really is long
    /// stretches of digital silence can pass that; raise the limit
    /// (`u64::MAX` removes it) when the input is trusted.
    pub fn with_output_limit(mut self, max_bytes: u64) -> Self {
        self.output_limit = max_bytes;
        self
    }

    /// The current output limit in bytes.
    pub fn output_limit(&self) -> u64 {
        self.output_limit
    }

    /// Rebind an already-parsed [`FileInfo`] to the buffer it was
    /// parsed from — lets a caller that keeps its own `FileInfo`
    /// (e.g. the framework registry adapter) skip re-walking the
    /// header/tail per frame. The buffer must be at least as long as
    /// the one the info was parsed from; every per-frame accessor
    /// still bounds-checks against the buffer it is handed.
    pub fn from_parsed(data: &'a [u8], info: FileInfo) -> Result<Self> {
        if data.len() < info.data_len() {
            return Err(Error::Truncated);
        }
        Ok(ApeDecoder {
            data,
            info,
            output_limit: default_output_limit(data.len()),
        })
    }

    /// The parsed header/tail view.
    pub fn info(&self) -> &FileInfo {
        &self.info
    }

    /// Number of frames.
    pub fn frame_count(&self) -> u32 {
        self.info.total_frames
    }

    /// The raw byte slice of frame `index`, per the seek table.
    pub fn frame_bytes(&self, index: u32) -> Result<&'a [u8]> {
        let (start, end) = self.info.frame_byte_range(index)?;
        let start = usize::try_from(start).map_err(|_| Error::Truncated)?;
        let end = usize::try_from(end).map_err(|_| Error::Truncated)?;
        self.data.get(start..end).ok_or(Error::Truncated)
    }

    /// The audio-data region — the frame bit array's word grid is
    /// anchored at its start. When the buffer ends before the declared
    /// payload does (a file cut short), the region is the part that is
    /// present: frames lying wholly inside it still decode, later ones
    /// report [`Error::Truncated`].
    pub fn audio_region(&self) -> Result<&'a [u8]> {
        let start = self.info.audio_data_offset;
        let end = usize::try_from(self.info.audio_data_end())
            .unwrap_or(usize::MAX)
            .min(self.data.len());
        self.data.get(start..end).ok_or(Error::Truncated)
    }

    /// Byte offset of frame `index` within the audio region.
    fn frame_offset(&self, index: u32) -> Result<usize> {
        usize::try_from(self.info.frame_offset_in_audio(index)?).map_err(|_| Error::Truncated)
    }

    /// Whether the stream's residuals need the 64-bit path (32-bit
    /// samples).
    fn is_wide(&self) -> bool {
        self.info.bits_per_sample == 32
    }

    /// Decode frame `index` through the entropy layer. A 32-bit-sample
    /// stream's residuals do not fit this 32-bit view and report
    /// [`Error::Unsupported`]; its PCM is available through the
    /// `decode_frame*` methods.
    pub fn frame_residuals(&self, index: u32) -> Result<FrameResiduals> {
        if self.is_wide() {
            return Err(Error::Unsupported(
                "32-bit residual arrays of a 32-bit-sample stream",
            ));
        }
        decode_frame_residuals(
            self.audio_region()?,
            self.frame_offset(index)?,
            self.info.version,
            self.info.channels,
            self.info.frame_blocks(index)?,
        )
    }

    /// The frame's per-channel PCM together with its prologue, both
    /// sample widths.
    fn frame_pcm_and_prologue(&self, index: u32) -> Result<(Vec<Vec<i32>>, FramePrologue)> {
        FrameShape::of(&self.info).decode(
            self.audio_region()?,
            self.frame_offset(index)?,
            self.info.frame_blocks(index)?,
            self.output_limit,
        )
    }

    /// Decode frame `index` as far as the staged material allows:
    /// exact PCM for every file of version 3930 or above (and for
    /// flag-determined all-silent frames of any version), residual
    /// arrays for pre-3930 files whose predictor form is outside the
    /// staged material (§6.2).
    pub fn decode_frame(&self, index: u32) -> Result<FrameDecode> {
        if self.is_wide() {
            return Ok(FrameDecode::Pcm(self.frame_pcm_and_prologue(index)?.0));
        }
        let out = self.frame_residuals(index)?;
        if out.silent {
            // All-silent: the residual arrays are the PCM (zeros), one
            // per channel.
            return Ok(FrameDecode::Pcm(out.arrays));
        }
        match frame_pcm_at_depth(
            &out,
            self.info.version,
            self.info.compression_level,
            self.info.channels,
            self.info.bits_per_sample,
        ) {
            Ok(pcm) => Ok(FrameDecode::Pcm(pcm)),
            Err(Error::NotImplemented) => Ok(FrameDecode::Residuals(out)),
            Err(e) => Err(e),
        }
    }

    /// Decode frame `index` to per-channel PCM samples. Unlike
    /// [`Self::decode_frame`] this never falls back to residual
    /// arrays: a pre-3930 file surfaces [`Error::NotImplemented`].
    pub fn decode_frame_pcm(&self, index: u32) -> Result<Vec<Vec<i32>>> {
        Ok(self.frame_pcm_and_prologue(index)?.0)
    }

    /// Decode frame `index` into the stored interleaved PCM byte order
    /// (the §6.9 per-bit-depth layout — what a WAV `data` chunk
    /// carries) and verify it against the frame's stored CRC.
    pub fn decode_frame_bytes(&self, index: u32) -> Result<Vec<u8>> {
        FrameShape::of(&self.info).decode_bytes(
            self.audio_region()?,
            self.frame_offset(index)?,
            self.info.frame_blocks(index)?,
            self.output_limit,
        )
    }

    /// Decode the whole file into one interleaved PCM byte stream,
    /// every frame CRC-verified. The total is checked against the
    /// output limit ([`Self::with_output_limit`]) and reserved
    /// fallibly before the first frame is decoded.
    pub fn decode_all_bytes(&self) -> Result<Vec<u8>> {
        let total = self
            .info
            .pcm_bytes()
            .filter(|&t| t <= self.output_limit)
            .ok_or(Error::LimitExceeded(
                "the stream decodes to more PCM than the output limit",
            ))?;
        let total = usize::try_from(total)
            .map_err(|_| Error::LimitExceeded("decoded PCM does not fit in memory"))?;
        let mut out = Vec::new();
        out.try_reserve_exact(total)
            .map_err(|_| Error::LimitExceeded("decoded PCM does not fit in memory"))?;
        for i in 0..self.frame_count() {
            out.extend_from_slice(&self.decode_frame_bytes(i)?);
        }
        Ok(out)
    }

    /// Verify frame `index`'s stored checksum against caller-supplied
    /// decoded PCM bytes (little-endian sample layout, channels
    /// interleaved — the stored WAV byte order).
    pub fn verify_frame_crc(&self, index: u32, pcm_bytes: &[u8]) -> Result<bool> {
        let audio = self.audio_region()?;
        let offset = self.frame_offset(index)?;
        if audio.len().checked_sub(offset).is_none_or(|a| a < 4) {
            return Err(Error::Truncated);
        }
        let mut input = BitInput::new_le_words(audio, (offset as u64) * 8);
        Ok(FramePrologue::read(&mut input).matches_pcm_crc(pcm_bytes))
    }
}

/// The stream facts one frame's decode depends on. Frames are
/// independent (§6.10.1: nothing but the bit-array position survives a
/// frame boundary), so this plus the frame's bytes and block count is
/// everything a decode needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FrameShape {
    pub(crate) version: u16,
    pub(crate) level: crate::header::CompressionLevel,
    pub(crate) channels: u16,
    pub(crate) bits_per_sample: u16,
}

impl FrameShape {
    pub(crate) fn of(info: &FileInfo) -> Self {
        FrameShape {
            version: info.version,
            level: info.compression_level,
            channels: info.channels,
            bits_per_sample: info.bits_per_sample,
        }
    }

    /// Bytes of interleaved PCM a frame of `blocks` blocks decodes
    /// to, checked against `max_bytes`.
    fn frame_bytes(&self, blocks: u32, max_bytes: u64) -> Result<usize> {
        let bytes =
            u64::from(blocks) * u64::from(self.channels) * u64::from(self.bits_per_sample / 8);
        if bytes > max_bytes {
            return Err(Error::LimitExceeded(
                "a frame decodes to more PCM than the output limit",
            ));
        }
        usize::try_from(bytes).map_err(|_| Error::LimitExceeded("frame does not fit in memory"))
    }

    /// Decode the frame at byte `offset` of `audio` (a slice whose
    /// start lies on the bit array's word grid) into per-channel PCM.
    /// `max_bytes` bounds the PCM the frame may expand to.
    pub(crate) fn decode(
        &self,
        audio: &[u8],
        offset: usize,
        blocks: u32,
        max_bytes: u64,
    ) -> Result<(Vec<Vec<i32>>, FramePrologue)> {
        self.frame_bytes(blocks, max_bytes)?;
        let (pcm, prologue) = if self.bits_per_sample == 32 {
            let out =
                decode_frame_residuals_wide(audio, offset, self.version, self.channels, blocks)?;
            let pcm = frame_pcm_wide(&out, self.version, self.level, self.channels)?;
            (pcm, out.prologue)
        } else {
            let out = decode_frame_residuals(audio, offset, self.version, self.channels, blocks)?;
            let prologue = out.prologue;
            let pcm = if out.silent {
                out.arrays
            } else {
                frame_pcm_at_depth(
                    &out,
                    self.version,
                    self.level,
                    self.channels,
                    self.bits_per_sample,
                )?
            };
            (pcm, prologue)
        };
        if crate::pcm::multichannel_pairs(usize::from(self.channels), self.bits_per_sample)
            .is_none()
        {
            // No reference layout exists for this shape (see
            // `multichannel_pairs`): the unpaired reading stands only
            // if the frame's own checksum vouches for it.
            let bytes = interleave_pcm_bytes(&pcm, self.bits_per_sample)?;
            if !prologue.matches_pcm_crc(&bytes) {
                return Err(Error::Unsupported("seven-channel streams at 16 or 24 bits"));
            }
        }
        Ok((pcm, prologue))
    }

    /// [`Self::decode`] assembled into the stored interleaved byte
    /// order and verified against the frame's stored CRC.
    pub(crate) fn decode_bytes(
        &self,
        audio: &[u8],
        offset: usize,
        blocks: u32,
        max_bytes: u64,
    ) -> Result<Vec<u8>> {
        let len = self.frame_bytes(blocks, max_bytes)?;
        let mismatch = Error::Malformed("stored frame CRC disagrees with the decoded PCM");
        // A frame flagged wholly silent is its fill byte repeated: no
        // sample arrays are built for it.
        if let Some(prologue) = silent_frame_prologue(audio, offset, self.channels) {
            let fill = if self.bits_per_sample == 8 { 0x80 } else { 0 };
            let mut bytes = Vec::new();
            bytes
                .try_reserve_exact(len)
                .map_err(|_| Error::LimitExceeded("frame does not fit in memory"))?;
            bytes.resize(len, fill);
            return if prologue.matches_pcm_crc(&bytes) {
                Ok(bytes)
            } else {
                Err(mismatch)
            };
        }
        let (pcm, prologue) = self.decode(audio, offset, blocks, max_bytes)?;
        let bytes = interleave_pcm_bytes(&pcm, self.bits_per_sample)?;
        if !prologue.matches_pcm_crc(&bytes) {
            return Err(mismatch);
        }
        Ok(bytes)
    }
}

/// [`DeltaSource`] adapter over one decoded frame, wiring the vendor
/// entropy layer behind the [`crate::pipeline::decode_frame`] walk:
/// the interleaved coded arrays are materialised once, then served
/// per-channel in the pinned unpack order. A pseudo-stereo frame
/// serves its single shared array to both channels.
#[derive(Debug, Clone)]
#[doc(hidden)]
pub struct FrameDeltaSource {
    arrays: Vec<Vec<i32>>,
    pseudo_stereo: bool,
}

impl FrameDeltaSource {
    /// Build the source by running the entropy layer over the frame at
    /// `frame_byte_offset` within the `audio` region (see
    /// [`decode_frame_residuals`]).
    pub fn decode(
        audio: &[u8],
        frame_byte_offset: usize,
        file_version: u16,
        channels: u16,
        blocks: u32,
    ) -> Result<Self> {
        let out = decode_frame_residuals(audio, frame_byte_offset, file_version, channels, blocks)?;
        let pseudo_stereo = channels == 2 && out.arrays.len() == 1;
        Ok(FrameDeltaSource {
            arrays: out.arrays,
            pseudo_stereo,
        })
    }

    /// One decoded array per coded channel.
    pub fn arrays(&self) -> &[Vec<i32>] {
        &self.arrays
    }
}

impl DeltaSource for FrameDeltaSource {
    fn unpack_deltas(&mut self, channel: usize, out: &mut [i32]) -> Result<()> {
        let idx = if self.pseudo_stereo { 0 } else { channel };
        let arr = self
            .arrays
            .get(idx)
            .ok_or(Error::Malformed("channel index past coded arrays"))?;
        if arr.len() != out.len() {
            return Err(Error::Malformed("frame length disagrees with delta array"));
        }
        out.copy_from_slice(arr);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{CorrelationRounding, FrameChannels, decode_frame};

    #[test]
    fn frame_delta_source_serves_channels_in_unpack_order() {
        let src = FrameDeltaSource {
            arrays: vec![vec![1, 2, 3], vec![4, 5, 6]],
            pseudo_stereo: false,
        };
        let mut s = src.clone();
        let mut buf = [0i32; 3];
        s.unpack_deltas(0, &mut buf).unwrap();
        assert_eq!(buf, [1, 2, 3]);
        s.unpack_deltas(1, &mut buf).unwrap();
        assert_eq!(buf, [4, 5, 6]);
        // Length mismatch is a hard error.
        let mut short = [0i32; 2];
        assert!(matches!(
            s.unpack_deltas(0, &mut short),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn pseudo_stereo_serves_the_shared_array_to_both_channels() {
        let mut src = FrameDeltaSource {
            arrays: vec![vec![7, 8]],
            pseudo_stereo: true,
        };
        let mut a = [0i32; 2];
        let mut b = [0i32; 2];
        src.unpack_deltas(0, &mut a).unwrap();
        src.unpack_deltas(1, &mut b).unwrap();
        assert_eq!(a, b);
        assert_eq!(a, [7, 8]);
    }

    #[test]
    fn delta_source_plugs_into_the_pinned_pipeline_walk() {
        // The wiki-pinned frame walk over the entropy boundary: no
        // filters (identity), stereo correlation over the two arrays.
        let mut src = FrameDeltaSource {
            arrays: vec![vec![10, 4], vec![4, 2]],
            pseudo_stereo: false,
        };
        let out = decode_frame(
            &mut src,
            FrameChannels::Stereo,
            2,
            |_ch, _arr| Ok(()),
            CorrelationRounding::TruncatingDiv,
        )
        .unwrap();
        assert_eq!(out, vec![vec![12, 5], vec![8, 3]]);
    }
}
