//! The `.ape` container through the `oxideav-core` registry: probe,
//! frame-packet demux, decode, sample-exact seeking, and the muxer.
#![cfg(feature = "registry")]

use oxideav_ape::{CompressionLevel, EncoderConfig, FileInfo, StreamHeader, encode_pcm};
use oxideav_core::{
    CodecId, CodecParameters, Decoder, Demuxer, Error as CoreError, Frame, Packet, RuntimeContext,
    SampleFormat, StreamInfo, TimeBase,
};
use std::io::{Cursor, Seek, SeekFrom, Write};
use std::sync::{Arc, Mutex};

const TWO_FRAME: &[u8] = include_bytes!("fixtures/two_frame_mono8k.ape");
const MC6: &[u8] = include_bytes!("fixtures/mc6_24b_c3000.ape");
const S32: &[u8] = include_bytes!("fixtures/s32_stereo_noise_c2000.ape");

fn context() -> RuntimeContext {
    let mut ctx = RuntimeContext::new();
    oxideav_ape::register(&mut ctx);
    ctx
}

fn open(ctx: &RuntimeContext, file: &[u8]) -> Box<dyn Demuxer> {
    let mut input = Cursor::new(file.to_vec());
    let name = ctx.containers.probe_input(&mut input, None).unwrap();
    assert_eq!(name, "ape");
    ctx.containers
        .open_demuxer(&name, Box::new(input), &ctx.codecs)
        .unwrap()
}

fn decoder(ctx: &RuntimeContext, demux: &dyn Demuxer) -> Box<dyn Decoder> {
    ctx.codecs
        .first_decoder(&demux.streams()[0].params)
        .unwrap()
}

/// Deterministic multi-frame test stream: `blocks` blocks of a
/// per-channel integer ramp with a little pseudo-noise, encoded with
/// `per_frame` blocks per frame.
fn stream(
    channels: u16,
    bits: u16,
    blocks: usize,
    per_frame: u32,
    level: CompressionLevel,
) -> Vec<u8> {
    let full = (1i64 << (bits - 1)) - 1;
    let mut state = 0x1234_5678u64 + u64::from(channels) + u64::from(bits);
    let pcm: Vec<Vec<i32>> = (0..channels)
        .map(|c| {
            (0..blocks)
                .map(|i| {
                    state = (state * 1_103_515_245 + 12_345) % (1 << 31);
                    let ramp = (i as i64 * (37 + i64::from(c))) % (full / 2) - full / 4;
                    (ramp + (state >> 8) as i64 % 64) as i32
                })
                .collect()
        })
        .collect();
    let cfg = EncoderConfig::new(level, channels, 44100, bits).with_blocks_per_frame(per_frame);
    encode_pcm(cfg, &pcm).unwrap()
}

/// Whole-file reference decode through the standalone API.
fn reference(file: &[u8]) -> Vec<u8> {
    oxideav_ape::ApeDecoder::new(file)
        .unwrap()
        .decode_all_bytes()
        .unwrap()
}

/// Drain the demuxer from its current position through `dec`.
fn decode_rest(demux: &mut dyn Demuxer, dec: &mut dyn Decoder) -> (Option<i64>, Vec<u8>) {
    let mut first_pts = None;
    let mut out = Vec::new();
    loop {
        match demux.next_packet() {
            Ok(packet) => {
                assert!(packet.flags.keyframe);
                assert_eq!(packet.pts, packet.dts);
                dec.send_packet(&packet).unwrap();
                match dec.receive_frame().unwrap() {
                    Frame::Audio(a) => {
                        assert_eq!(a.pts, packet.pts);
                        assert_eq!(Some(i64::from(a.samples)), packet.duration);
                        first_pts = first_pts.or(a.pts);
                        out.extend_from_slice(&a.data[0]);
                    }
                    other => panic!("{other:?}"),
                }
            }
            Err(CoreError::Eof) => break,
            Err(e) => panic!("{e}"),
        }
    }
    dec.flush().unwrap();
    assert!(matches!(dec.receive_frame(), Err(CoreError::Eof)));
    (first_pts, out)
}

#[test]
fn demuxed_frames_decode_to_the_whole_file_pcm() {
    let ctx = context();
    let files: Vec<(Vec<u8>, SampleFormat)> = vec![
        (TWO_FRAME.to_vec(), SampleFormat::S16),
        (MC6.to_vec(), SampleFormat::S24),
        (S32.to_vec(), SampleFormat::S32),
        (
            stream(2, 16, 5000, 512, CompressionLevel::High),
            SampleFormat::S16,
        ),
        (
            stream(1, 8, 3000, 700, CompressionLevel::Fast),
            SampleFormat::U8,
        ),
        (
            stream(2, 32, 2500, 1000, CompressionLevel::Normal),
            SampleFormat::S32,
        ),
        (
            stream(4, 24, 2000, 333, CompressionLevel::ExtraHigh),
            SampleFormat::S24,
        ),
    ];
    for (file, format) in &files {
        let info = FileInfo::parse(file).unwrap();
        let mut demux = open(&ctx, file);
        assert_eq!(demux.format_name(), "ape");
        let s = &demux.streams()[0];
        assert_eq!(s.params.sample_rate, Some(info.sample_rate));
        assert_eq!(s.params.channels, Some(info.channels));
        assert_eq!(s.params.sample_format, Some(*format));
        assert_eq!(s.duration, Some(info.total_blocks() as i64));
        assert_eq!(s.time_base, TimeBase::new(1, i64::from(info.sample_rate)));
        assert_eq!(
            StreamHeader::parse(&s.params.extradata).unwrap(),
            Some(StreamHeader::from_info(&info))
        );
        assert_eq!(
            demux.duration_micros(),
            info.duration_micros().map(|d| d as i64)
        );
        let mut dec = decoder(&ctx, demux.as_ref());
        let out = dec.output_params().expect("known from the stream header");
        assert_eq!(out.sample_format, Some(*format));
        assert_eq!(out.channels, Some(info.channels));
        let (first, pcm) = decode_rest(demux.as_mut(), dec.as_mut());
        assert_eq!(first, Some(0));
        assert_eq!(pcm, reference(file));
    }
}

#[test]
fn seeking_lands_sample_exact_at_arbitrary_positions() {
    let ctx = context();
    let files = [
        stream(2, 16, 5000, 512, CompressionLevel::High),
        stream(2, 32, 2500, 1000, CompressionLevel::Normal),
        stream(6, 16, 1500, 250, CompressionLevel::Fast),
        stream(1, 24, 4097, 4096, CompressionLevel::Insane),
        TWO_FRAME.to_vec(),
    ];
    for file in &files {
        let info = FileInfo::parse(file).unwrap();
        let align = info.block_align() as usize;
        let total = info.total_blocks();
        let whole = reference(file);
        let mut demux = open(&ctx, file);
        let mut dec = decoder(&ctx, demux.as_ref());
        // Frame edges, their neighbours, and a pseudo-random spread.
        let per = u64::from(info.blocks_per_frame);
        let mut targets = vec![0, 1, total / 2, total - 1];
        for f in 1..u64::from(info.total_frames) {
            targets.extend([f * per - 1, f * per, f * per + 1]);
        }
        let mut state = 0x9E37_79B9u64;
        for _ in 0..40 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            targets.push((state >> 33) % total);
        }
        targets.retain(|&t| t < total);
        for target in targets {
            let landed = demux.seek_to(0, target as i64).unwrap();
            assert!(
                landed <= target as i64 && landed >= 0,
                "{landed} vs {target}"
            );
            assert_eq!(landed as u64 % per, 0, "lands on a frame start");
            assert!((target - landed as u64) < per);
            dec.reset().unwrap();
            let (first, pcm) = decode_rest(demux.as_mut(), dec.as_mut());
            assert_eq!(first, Some(landed));
            // Dropping `target - landed` blocks lands exactly on the
            // target; everything from there to the end matches.
            let skip = (target as usize - landed as usize) * align;
            assert_eq!(
                &pcm[skip..],
                &whole[target as usize * align..],
                "target {target}"
            );
        }
        // Past the end clamps onto the last frame; negative onto the
        // first.
        let landed = demux.seek_to(0, i64::MAX).unwrap();
        assert_eq!(landed as u64, u64::from(info.total_frames - 1) * per);
        assert_eq!(demux.seek_to(0, -5).unwrap(), 0);
        assert!(demux.seek_to(1, 0).is_err());
    }
}

#[test]
fn large_headers_junk_prefixes_and_cut_files_open_cleanly() {
    let ctx = context();
    // A seek table past the demuxer's first read (20000 frames).
    let big = stream(1, 16, 20000 * 16, 16, CompressionLevel::Fast);
    let info = FileInfo::parse(&big).unwrap();
    assert!(info.audio_data_offset > 64 << 10);
    let mut demux = open(&ctx, &big);
    let mut dec = decoder(&ctx, demux.as_ref());
    assert_eq!(decode_rest(demux.as_mut(), dec.as_mut()).1, reference(&big));

    // A junk prefix (an ID3v2-shaped block) ahead of the magic.
    let file = stream(2, 16, 3000, 512, CompressionLevel::Normal);
    let mut prefixed = b"ID3\x04\x00\x00\x00\x00\x00\x77".to_vec();
    prefixed.resize(129, 0);
    prefixed.extend_from_slice(&file);
    let mut demux = open(&ctx, &prefixed);
    let mut dec = decoder(&ctx, demux.as_ref());
    assert_eq!(
        decode_rest(demux.as_mut(), dec.as_mut()).1,
        reference(&file)
    );

    // A file cut mid-stream: the frames that are whole still come out,
    // then a clean error — never a panic.
    let whole = reference(&file);
    let cut = &file[..file.len() * 2 / 3];
    let mut demux = open(&ctx, cut);
    let mut dec = decoder(&ctx, demux.as_ref());
    let mut pcm = Vec::new();
    let failed = loop {
        match demux.next_packet() {
            Ok(packet) => {
                dec.send_packet(&packet).unwrap();
                match dec.receive_frame() {
                    Ok(Frame::Audio(a)) => pcm.extend_from_slice(&a.data[0]),
                    Ok(other) => panic!("{other:?}"),
                    Err(_) => break true,
                }
            }
            Err(CoreError::Eof) => break false,
            Err(_) => break true,
        }
    };
    assert!(failed);
    assert!(!pcm.is_empty());
    assert_eq!(pcm, whole[..pcm.len()]);

    // A frame the seek table sizes far beyond its audio is not read
    // into memory: here the last frame claims 10 kB for 16 blocks.
    let mut bloated = stream(2, 16, 32, 16, CompressionLevel::Fast);
    let declared = u32::from_le_bytes(bloated[24..28].try_into().unwrap());
    bloated[24..28].copy_from_slice(&(declared + 10_000).to_le_bytes());
    bloated.extend(std::iter::repeat_n(0u8, 10_000));
    let mut demux = open(&ctx, &bloated);
    assert!(demux.next_packet().is_ok());
    assert!(matches!(
        demux.next_packet(),
        Err(CoreError::InvalidData(_))
    ));

    // Not an .ape file at all.
    let mut junk = Cursor::new(vec![0u8; 4096]);
    assert!(ctx.containers.probe_input(&mut junk, None).is_err());
    assert!(
        ctx.containers
            .open_demuxer("ape", Box::new(Cursor::new(vec![0u8; 4096])), &ctx.codecs)
            .is_err()
    );
}

/// A `Write + Seek` sink whose bytes stay readable after the muxer
/// that owns it is dropped.
#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Cursor<Vec<u8>>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().write(buf)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Seek for Shared {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        self.0.lock().unwrap().seek(pos)
    }
}

fn encoder_params(rate: u32, channels: u16, format: SampleFormat) -> CodecParameters {
    let mut p = CodecParameters::audio(CodecId::new("ape"));
    p.sample_rate = Some(rate);
    p.channels = Some(channels);
    p.sample_format = Some(format);
    p
}

#[test]
fn encoder_to_muxer_to_demuxer_round_trip() {
    let ctx = context();
    let mut params = encoder_params(48000, 2, SampleFormat::S16);
    params.options.insert("compression_level", "high");
    params.options.insert("ape.blocks_per_frame", "1024");
    // Track records a pipeline forwards from the source container are
    // not this codec's options.
    params.options.insert("mkv.codec_delay", "0");
    params.options.insert("mp4.handler_name", "SoundHandler");
    let mut enc = ctx.codecs.first_encoder(&params).unwrap();
    let pcm: Vec<u8> = (0..4000u32)
        .flat_map(|i| {
            let l = ((i * 37) % 2000) as i16 - 1000;
            let r = ((i * 91) % 3000) as i16 - 1500;
            [l.to_le_bytes(), r.to_le_bytes()].concat()
        })
        .collect();
    for chunk in pcm.chunks(4 * 777) {
        enc.send_frame(&Frame::Audio(oxideav_core::AudioFrame {
            samples: (chunk.len() / 4) as u32,
            pts: None,
            data: vec![chunk.to_vec()],
        }))
        .unwrap();
    }
    enc.flush().unwrap();
    let packet: Packet = enc.receive_packet().unwrap();

    let sink = Shared::default();
    let stream = StreamInfo {
        index: 0,
        time_base: TimeBase::new(1, 48000),
        duration: None,
        start_time: None,
        params: enc.output_params().clone(),
    };
    let mut mux = ctx
        .containers
        .open_muxer("ape", Box::new(sink.clone()), std::slice::from_ref(&stream))
        .unwrap();
    mux.write_header().unwrap();
    mux.write_packet(&packet).unwrap();
    assert!(mux.write_packet(&packet).is_err(), "one file per muxer");
    mux.write_trailer().unwrap();
    drop(mux);
    let file = sink.0.lock().unwrap().get_ref().clone();

    let info = FileInfo::parse(&file).unwrap();
    assert_eq!(info.compression_level, CompressionLevel::High);
    assert_eq!(info.blocks_per_frame, 1024);
    assert_eq!(info.total_frames, 4);
    let mut demux = open(&ctx, &file);
    let mut dec = decoder(&ctx, demux.as_ref());
    assert_eq!(decode_rest(demux.as_mut(), dec.as_mut()).1, pcm);

    // Demuxed frame packets are not a file; the muxer says so.
    let mut demux = open(&ctx, &file);
    let frame_packet = demux.next_packet().unwrap();
    let mut mux = ctx
        .containers
        .open_muxer(
            "ape",
            Box::new(Shared::default()),
            std::slice::from_ref(&stream),
        )
        .unwrap();
    assert!(matches!(
        mux.write_packet(&frame_packet),
        Err(CoreError::Unsupported(_))
    ));
    // Wrong stream sets are refused at open.
    assert!(
        ctx.containers
            .open_muxer("ape", Box::new(Shared::default()), &[])
            .is_err()
    );
}

#[test]
fn encoder_option_namespaces() {
    let ctx = context();
    // Unknown bare keys and unknown keys in the codec's own namespace
    // stay errors.
    for key in ["no_such_option", "ape.no_such_option"] {
        let mut params = encoder_params(44100, 2, SampleFormat::S16);
        params.options.insert(key, "1");
        assert!(ctx.codecs.first_encoder(&params).is_err(), "{key}");
    }
    // Foreign-namespaced keys are ignored, whatever they hold.
    let mut params = encoder_params(44100, 2, SampleFormat::S16);
    for key in [
        "avi.strh.rate",
        "mkv.CodecDelay",
        "mp4.elst",
        "mov.compression_level",
    ] {
        params.options.insert(key, "not-a-number");
    }
    assert!(ctx.codecs.first_encoder(&params).is_ok());
    // 32-bit and multichannel shapes are accepted; unsupported ones
    // are refused up front.
    assert!(
        ctx.codecs
            .first_encoder(&encoder_params(96000, 6, SampleFormat::S32))
            .is_ok()
    );
    assert!(
        ctx.codecs
            .first_encoder(&encoder_params(48000, 7, SampleFormat::S16))
            .is_err()
    );
    assert!(
        ctx.codecs
            .first_encoder(&encoder_params(48000, 2, SampleFormat::F32))
            .is_err()
    );
}

#[test]
fn hostile_frame_packets_and_stream_headers_are_errors() {
    let ctx = context();
    let file = stream(2, 16, 2000, 512, CompressionLevel::Normal);
    let mut demux = open(&ctx, &file);
    let params = demux.streams()[0].params.clone();
    let good = demux.next_packet().unwrap();

    // Every truncation and a spread of single-byte corruptions of a
    // real frame packet: an error or (where the corruption misses the
    // payload's meaning) the right PCM, never a panic.
    let mut dec = ctx.codecs.first_decoder(&params).unwrap();
    for len in 0..good.data.len().min(64) {
        let mut p = good.clone();
        p.data.truncate(len);
        dec.send_packet(&p).unwrap();
        assert!(dec.receive_frame().is_err(), "length {len}");
    }
    for pos in (0..good.data.len()).step_by(3) {
        let mut p = good.clone();
        p.data[pos] ^= 0x5A;
        dec.send_packet(&p).unwrap();
        let _ = dec.receive_frame();
    }
    // A block count the payload cannot hold.
    let mut p = good.clone();
    p.data[1..5].copy_from_slice(&4_000_000u32.to_le_bytes());
    dec.send_packet(&p).unwrap();
    assert!(dec.receive_frame().is_err());

    // A stream header with out-of-range fields is refused when the
    // decoder is built.
    let mut bad = params.clone();
    bad.extradata[10..12].copy_from_slice(&0u16.to_le_bytes()); // channels
    assert!(ctx.codecs.first_decoder(&bad).is_err());
    let mut bad = params.clone();
    bad.extradata[8..10].copy_from_slice(&6144u16.to_le_bytes()); // bits
    assert!(ctx.codecs.first_decoder(&bad).is_err());
    // Foreign extradata selects the whole-file contract.
    let mut other = params;
    other.extradata = b"fLaC".to_vec();
    let mut dec = ctx.codecs.first_decoder(&other).unwrap();
    dec.send_packet(&Packet::new(0, TimeBase::new(1, 44100), file.clone()))
        .unwrap();
    dec.flush().unwrap();
    assert!(matches!(dec.receive_frame(), Ok(Frame::Audio(_))));
}
