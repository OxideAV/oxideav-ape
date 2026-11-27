//! `.ape` container wire-up for the `oxideav-core` registry: a
//! seekable demuxer that hands out **one packet per APE frame**, the
//! matching muxer for the encoder's whole-file packet, and the content
//! probe.
//!
//! An `.ape` file is one bit array (§4.1) cut into frames by the seek
//! table, and every frame is independently decodable (§6.10.1 — the
//! predictor, the entropy state and the coder are all reset at a frame
//! boundary). The demuxer therefore reads the header once, then serves
//! frames straight from the file by seek-table position, without ever
//! holding the whole file:
//!
//! * the stream's [`CodecParameters::extradata`] carries a
//!   [`StreamHeader`] — the few header fields a frame decode depends
//!   on (version, level, depth, channels, rate, blocks per frame);
//! * each packet is a [`FramePacket`]: the frame's block count, the
//!   byte offset of the frame inside the packet's data, and the bytes
//!   of the bit-array words the frame occupies (word-aligned, plus the
//!   coder's read-ahead). `pts` is the index of the frame's first
//!   block in a `1 / sample_rate` time base and every packet is a key
//!   frame.
//!
//! Both records are this crate's own carriage between its demuxer and
//! its decoder; they are not part of the file format.
//!
//! Seeking: [`Demuxer::seek_to`] positions on the frame that holds the
//! requested block and returns that frame's first block, so a caller
//! drops `target - returned` decoded blocks to land exactly on the
//! target.
//!
//! Tags: bytes before the `'MAC '` magic and after the terminating
//! data are skipped. The layout of the tag blocks themselves is not in
//! the staged material, so no metadata is reported.

use crate::error::Error as ApeError;
use crate::file_header::{FileInfo, MAX_BLOCKS_PER_FRAME, MAX_CHANNELS};
use crate::header::{CompressionLevel, MAGIC};
use crate::registry::{CODEC_ID, sample_format_for};
use oxideav_core::{
    CodecId, CodecParameters, CodecResolver, Demuxer, Error as CoreError, Muxer, Packet, ProbeData,
    ProbeScore, ReadSeek, Result as CoreResult, RuntimeContext, StreamInfo, TimeBase, WriteSeek,
};
use std::io::{Read, Seek, SeekFrom, Write};

/// Registered container name.
pub const CONTAINER_NAME: &str = "ape";

/// Tag opening a [`StreamHeader`] record.
const STREAM_HEADER_TAG: [u8; 4] = *b"APEh";

/// Size of an encoded [`StreamHeader`].
pub const STREAM_HEADER_LEN: usize = 20;

/// Size of the fixed part of a [`FramePacket`].
pub const FRAME_PACKET_HEAD_LEN: usize = 5;

/// Extra bytes past a frame's last word that travel with it: the
/// coder's register read-ahead.
const FRAME_READ_AHEAD: u64 = 8;

/// Largest junk prefix the demuxer searches for the magic.
const MAX_JUNK_SEARCH: u64 = 16 << 20;

/// Largest header region (junk prefix, descriptor, header, seek table
/// and stored WAV header together) the demuxer reads into memory. A
/// day of 192 kHz audio is under a megabyte of seek table.
const MAX_HEAD_BYTES: u64 = 64 << 20;

/// The stream facts a frame decode depends on, as carried in the
/// demuxed stream's extradata.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct StreamHeader {
    /// File version (`spec version × 1000`).
    pub version: u16,
    /// Compression profile.
    pub compression_level: CompressionLevel,
    /// Bits per sample.
    pub bits_per_sample: u16,
    /// Channel count.
    pub channels: u16,
    /// Sample rate in Hz.
    pub sample_rate: u32,
    /// Blocks per non-final frame.
    pub blocks_per_frame: u32,
}

impl StreamHeader {
    /// The record for a parsed file.
    pub fn from_info(info: &FileInfo) -> Self {
        StreamHeader {
            version: info.version,
            compression_level: info.compression_level,
            bits_per_sample: info.bits_per_sample,
            channels: info.channels,
            sample_rate: info.sample_rate,
            blocks_per_frame: info.blocks_per_frame,
        }
    }

    /// Serialise (little-endian fields after a 4-byte tag).
    pub fn encode(&self) -> [u8; STREAM_HEADER_LEN] {
        let mut out = [0u8; STREAM_HEADER_LEN];
        out[0..4].copy_from_slice(&STREAM_HEADER_TAG);
        out[4..6].copy_from_slice(&self.version.to_le_bytes());
        out[6..8].copy_from_slice(&self.compression_level.as_u16().to_le_bytes());
        out[8..10].copy_from_slice(&self.bits_per_sample.to_le_bytes());
        out[10..12].copy_from_slice(&self.channels.to_le_bytes());
        out[12..16].copy_from_slice(&self.sample_rate.to_le_bytes());
        out[16..20].copy_from_slice(&self.blocks_per_frame.to_le_bytes());
        out
    }

    /// Parse and validate a record. `Ok(None)` when `bytes` does not
    /// open with the record tag (not this crate's extradata); an error
    /// when it does but the fields are out of range.
    pub fn parse(bytes: &[u8]) -> Result<Option<Self>, ApeError> {
        let Some(b) = bytes.first_chunk::<STREAM_HEADER_LEN>() else {
            return Ok(None);
        };
        if b[0..4] != STREAM_HEADER_TAG {
            return Ok(None);
        }
        let u16_at = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
        let u32_at = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let header = StreamHeader {
            version: u16_at(4),
            compression_level: CompressionLevel::from_u16(u16_at(6))?,
            bits_per_sample: u16_at(8),
            channels: u16_at(10),
            sample_rate: u32_at(12),
            blocks_per_frame: u32_at(16),
        };
        if header.channels == 0 || header.channels > MAX_CHANNELS {
            return Err(ApeError::Malformed("channel count outside 1..=32"));
        }
        if !matches!(header.bits_per_sample, 8 | 16 | 24 | 32) {
            return Err(ApeError::Malformed(
                "bits per sample outside {8, 16, 24, 32}",
            ));
        }
        if header.sample_rate == 0 {
            return Err(ApeError::Malformed("sample rate is zero"));
        }
        if header.blocks_per_frame == 0 || header.blocks_per_frame > MAX_BLOCKS_PER_FRAME {
            return Err(ApeError::Malformed(
                "blocks per frame outside the accepted range",
            ));
        }
        Ok(Some(header))
    }
}

/// One demuxed frame, as laid out in a packet's data: a one-byte
/// offset (0..=3) of the frame's first byte within the word-aligned
/// payload, the frame's block count (`u32`, little-endian), then the
/// payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct FramePacket<'a> {
    /// Byte offset of the frame inside [`Self::words`] (0..=3).
    pub offset: u8,
    /// Blocks the frame decodes to.
    pub blocks: u32,
    /// The bit-array bytes, starting on the word grid.
    pub words: &'a [u8],
}

impl<'a> FramePacket<'a> {
    /// Split a packet's data.
    pub fn parse(data: &'a [u8]) -> Result<Self, ApeError> {
        let (head, words) = data
            .split_first_chunk::<FRAME_PACKET_HEAD_LEN>()
            .ok_or(ApeError::Truncated)?;
        let offset = head[0];
        if offset > 3 {
            return Err(ApeError::Malformed("frame packet offset outside 0..=3"));
        }
        let blocks = u32::from_le_bytes([head[1], head[2], head[3], head[4]]);
        if blocks > MAX_BLOCKS_PER_FRAME {
            return Err(ApeError::Malformed(
                "frame block count exceeds the sane bound",
            ));
        }
        Ok(FramePacket {
            offset,
            blocks,
            words,
        })
    }
}

fn to_core(e: ApeError) -> CoreError {
    match e {
        ApeError::Unsupported(_) | ApeError::NotImplemented => {
            CoreError::unsupported(e.to_string())
        }
        ApeError::LimitExceeded(_) => CoreError::resource_exhausted(e.to_string()),
        other => CoreError::invalid(other.to_string()),
    }
}

/// Seekable `.ape` demuxer: one packet per frame.
pub struct ApeDemuxer {
    input: Box<dyn ReadSeek>,
    info: FileInfo,
    streams: Vec<StreamInfo>,
    file_len: u64,
    next_frame: u32,
}

impl ApeDemuxer {
    /// Open `input`: read the header region (growing the read until
    /// the header, seek table and stored WAV header are all in), and
    /// describe the single audio stream.
    pub fn open(mut input: Box<dyn ReadSeek>) -> CoreResult<Self> {
        let file_len = input.seek(SeekFrom::End(0))?;
        let mut want: u64 = 64 << 10;
        let info = loop {
            let take = want.min(file_len);
            input.seek(SeekFrom::Start(0))?;
            let mut head = Vec::new();
            input.by_ref().take(take).read_to_end(&mut head)?;
            match FileInfo::parse(&head) {
                Ok(info) => break info,
                // Not enough of the file yet: the header structures (or
                // the magic behind a junk prefix) may lie further in.
                Err(ApeError::Truncated) if take < file_len.min(MAX_HEAD_BYTES) => {}
                Err(ApeError::InvalidMagic) if take < file_len.min(MAX_JUNK_SEARCH) => {}
                Err(e) => return Err(to_core(e)),
            }
            want = want.saturating_mul(4);
        };
        let info = info.rebased(file_len);
        if info.version < crate::predict::PREDICTOR_MIN_VERSION {
            return Err(CoreError::unsupported(
                "ape: streams older than version 3.93 are not decoded",
            ));
        }
        let format = sample_format_for(info.bits_per_sample)
            .ok_or_else(|| CoreError::unsupported("ape: unsupported sample depth"))?;
        let mut params = CodecParameters::audio(CodecId::new(CODEC_ID));
        params.sample_rate = Some(info.sample_rate);
        params.channels = Some(info.channels);
        params.sample_format = Some(format);
        params.extradata = StreamHeader::from_info(&info).encode().to_vec();
        let stream = StreamInfo {
            index: 0,
            time_base: TimeBase::new(1, i64::from(info.sample_rate)),
            duration: i64::try_from(info.total_blocks()).ok(),
            start_time: Some(0),
            params,
        };
        Ok(ApeDemuxer {
            input,
            info,
            streams: vec![stream],
            file_len,
            next_frame: 0,
        })
    }

    /// The parsed header/tail view.
    pub fn info(&self) -> &FileInfo {
        &self.info
    }
}

impl Demuxer for ApeDemuxer {
    fn format_name(&self) -> &str {
        CONTAINER_NAME
    }

    fn streams(&self) -> &[StreamInfo] {
        &self.streams
    }

    fn next_packet(&mut self) -> CoreResult<Packet> {
        let index = self.next_frame;
        if index >= self.info.total_frames {
            return Err(CoreError::Eof);
        }
        let blocks = self.info.frame_blocks(index).map_err(to_core)?;
        let audio_start = self.info.audio_data_offset as u64;
        // The audio region ends where the header says, or where the
        // file does if it was cut short.
        let audio_end = self.info.audio_data_end().min(self.file_len);
        let (start, end) = self.info.frame_byte_range(index).map_err(to_core)?;
        if start.saturating_add(4) > audio_end {
            return Err(CoreError::invalid(
                "ape: frame lies past the end of the file",
            ));
        }
        // Word-align both ends on the bit array's grid (anchored at
        // the audio start) and add the coder's read-ahead.
        let rel = start - audio_start;
        let first = audio_start + (rel & !3);
        let last = end
            .saturating_sub(audio_start)
            .saturating_add(3 + FRAME_READ_AHEAD)
            & !3;
        let last = audio_start.saturating_add(last).min(audio_end);
        // A frame of incompressible audio is a little larger than its
        // PCM; a seek table claiming far more than that for one frame
        // is not sizing a real frame.
        let pcm_bytes = u64::from(blocks) * u64::from(self.info.block_align());
        let span = last.saturating_sub(first);
        if span > pcm_bytes.saturating_mul(2).saturating_add(4096) {
            return Err(CoreError::invalid(
                "ape: seek table gives a frame far more bytes than its audio",
            ));
        }
        let len = usize::try_from(span)
            .map_err(|_| CoreError::invalid("ape: frame too large for this platform"))?;
        let mut data = Vec::with_capacity(FRAME_PACKET_HEAD_LEN + len);
        data.push((rel & 3) as u8);
        data.extend_from_slice(&blocks.to_le_bytes());
        self.input.seek(SeekFrom::Start(first))?;
        let read = self
            .input
            .by_ref()
            .take(len as u64)
            .read_to_end(&mut data)?;
        if read != len {
            return Err(CoreError::invalid("ape: file shorter than its frame data"));
        }
        let stream = &self.streams[0];
        let mut packet = Packet::new(0, stream.time_base, data);
        let pts = i64::try_from(self.info.frame_first_block(index).map_err(to_core)?).ok();
        packet.pts = pts;
        packet.dts = pts;
        packet.duration = Some(i64::from(blocks));
        packet.flags.keyframe = true;
        self.next_frame = index + 1;
        Ok(packet)
    }

    fn seek_to(&mut self, stream_index: u32, pts: i64) -> CoreResult<i64> {
        if stream_index != 0 {
            return Err(CoreError::invalid("ape: no such stream"));
        }
        // Every frame is a key frame: land on the frame holding the
        // requested block, clamped into the stream.
        let block = u64::try_from(pts).unwrap_or(0);
        let frame = match self.info.locate_block(block) {
            Some((frame, _)) => frame,
            None => self.info.total_frames - 1,
        };
        self.next_frame = frame;
        let first = self.info.frame_first_block(frame).map_err(to_core)?;
        Ok(i64::try_from(first).unwrap_or(i64::MAX))
    }

    fn duration_micros(&self) -> Option<i64> {
        self.info
            .duration_micros()
            .and_then(|d| i64::try_from(d).ok())
    }
}

/// Demuxer factory (the registry's `OpenDemuxerFn`).
pub fn open_demuxer(
    input: Box<dyn ReadSeek>,
    _codecs: &dyn CodecResolver,
) -> CoreResult<Box<dyn Demuxer>> {
    Ok(Box::new(ApeDemuxer::open(input)?))
}

/// `.ape` muxer: the encoder emits the finished file as one packet
/// (the header stores the frame count, seek table and digest, so it
/// exists only once the input has ended); the muxer writes it out.
pub struct ApeMuxer {
    output: Box<dyn WriteSeek>,
    written: bool,
}

impl Muxer for ApeMuxer {
    fn format_name(&self) -> &str {
        CONTAINER_NAME
    }

    fn write_header(&mut self) -> CoreResult<()> {
        Ok(())
    }

    fn write_packet(&mut self, packet: &Packet) -> CoreResult<()> {
        if self.written {
            return Err(CoreError::invalid(
                "ape: a second packet after the whole-file packet",
            ));
        }
        if !crate::is_ape_magic(&packet.data) {
            return Err(CoreError::unsupported(
                "ape: the muxer writes the encoder's whole-file packet; demuxed frame packets cannot be re-muxed",
            ));
        }
        self.output.write_all(&packet.data)?;
        self.written = true;
        Ok(())
    }

    fn write_trailer(&mut self) -> CoreResult<()> {
        self.output.flush()?;
        Ok(())
    }
}

/// Muxer factory (the registry's `OpenMuxerFn`): exactly one `ape`
/// stream.
pub fn open_muxer(
    output: Box<dyn WriteSeek>,
    streams: &[StreamInfo],
) -> CoreResult<Box<dyn Muxer>> {
    match streams {
        [one] if one.params.codec_id.as_str() == CODEC_ID => Ok(Box::new(ApeMuxer {
            output,
            written: false,
        })),
        _ => Err(CoreError::invalid(
            "ape: the container holds exactly one ape audio stream",
        )),
    }
}

/// Content probe: the magic at offset 0 is unambiguous; behind a
/// leading ID3v2 block (the junk prefix the format allows for) it is
/// a signature match, stronger with the extension.
pub fn probe(probe: &ProbeData) -> ProbeScore {
    let ext = probe.ext.is_some_and(|e| e.eq_ignore_ascii_case("ape"));
    if probe.buf.starts_with(&MAGIC) {
        100
    } else if probe.buf.starts_with(b"ID3") && FileInfo::find_magic(probe.buf).is_some() {
        if ext { 75 } else { 50 }
    } else if ext {
        25
    } else {
        0
    }
}

/// Install the container side into `ctx`.
pub(crate) fn register(ctx: &mut RuntimeContext) {
    ctx.containers
        .register_demuxer(CONTAINER_NAME, open_demuxer);
    ctx.containers.register_muxer(CONTAINER_NAME, open_muxer);
    ctx.containers.register_extension("ape", CONTAINER_NAME);
    ctx.containers.register_probe(CONTAINER_NAME, probe);
}
