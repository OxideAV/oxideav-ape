#![no_main]
//! Arbitrary PCM through the encoder and back. The input's first bytes
//! pick the shape (channels, depth, level, frame size, push chunking,
//! WAV-header pass-through); the rest is the PCM itself, so the fuzzer
//! owns every sample value. Encode must succeed for every valid shape
//! and decode must return the input exactly — through the standalone
//! API, through the streaming encoder, and through the registry.

use libfuzzer_sys::fuzz_target;
use oxideav_ape::{ApeDecoder, ApeEncoder, CompressionLevel, EncoderConfig, FileInfo, encode_wav};
use oxideav_core::{Frame, NullCodecResolver};
use std::io::Cursor;

fuzz_target!(|data: &[u8]| {
    let [shape, geometry, chunking, pcm @ ..] = data else {
        return;
    };
    let level = CompressionLevel::ALL[usize::from(shape % 5)];
    let bits = [8u16, 16, 24, 32][usize::from((shape / 5) % 4)];
    let channels = match (shape / 20) % 12 {
        0..=2 => 1u16,
        3..=6 => 2,
        7 => 3,
        8 => 4,
        9 => 5,
        10 => 6,
        _ => 9,
    };
    let per_frame = 1 + u32::from(*geometry) * 5;
    let align = usize::from(channels) * usize::from(bits / 8);
    // Bound the work per case; the deep cascades cost per sample.
    let pcm = &pcm[..pcm.len().min(align * 2048)];
    let pcm = &pcm[..pcm.len() - pcm.len() % align];
    let blocks = pcm.len() / align;

    let mut cfg = EncoderConfig::new(level, channels, 8000 + u32::from(*shape) * 733, bits)
        .with_blocks_per_frame(per_frame);
    if chunking & 0x80 != 0 {
        cfg = cfg
            .with_wav_header(Some(b"RIFF....WAVEjunk".to_vec()))
            .with_terminating_data(vec![1, 2, 3])
            .with_trailing_tag(vec![0xEE; 7]);
    }

    // Streaming pushes in fuzzer-chosen chunk sizes.
    let mut enc = ApeEncoder::new(cfg.clone()).expect("valid configuration");
    let step = (1 + usize::from(chunking & 0x7F)) * align;
    for chunk in pcm.chunks(step) {
        enc.push_interleaved_bytes(chunk)
            .expect("whole sample frames");
    }
    assert_eq!(enc.total_blocks(), blocks as u64);
    let file = enc.finish().expect("finish");

    // One-shot encode of the same input is byte-identical.
    let mut one_shot = ApeEncoder::new(cfg).unwrap();
    one_shot.push_interleaved_bytes(pcm).unwrap();
    assert_eq!(one_shot.finish().unwrap(), file);

    let info = FileInfo::parse(&file).expect("our own stream parses");
    assert_eq!(info.total_blocks(), blocks as u64);
    assert_eq!(info.channels, channels);
    assert_eq!(info.bits_per_sample, bits);
    assert_eq!(info.compression_level, level);
    let dec = ApeDecoder::new(&file).unwrap().with_output_limit(u64::MAX);
    assert_eq!(dec.decode_all_bytes().expect("decodes"), pcm);

    // The registry path sees the same audio.
    let mut demux = oxideav_ape::container::open_demuxer(
        Box::new(Cursor::new(file.clone())),
        &NullCodecResolver,
    )
    .expect("demuxer opens our own stream");
    let mut dec = oxideav_ape::make_decoder(&demux.streams()[0].params).unwrap();
    let mut out = Vec::with_capacity(pcm.len());
    while let Ok(packet) = demux.next_packet() {
        dec.send_packet(&packet).unwrap();
        match dec.receive_frame().expect("frame decodes") {
            Frame::Audio(a) => out.extend_from_slice(&a.data[0]),
            _ => unreachable!(),
        }
    }
    assert_eq!(out, pcm);

    // The WAV entry point: arbitrary bytes as a would-be WAV file
    // (error or a stream that decodes), then a well-formed one.
    if let Ok(ape) = encode_wav(data, level) {
        let _ = ApeDecoder::new(&ape).map(|d| d.with_output_limit(8 << 20).decode_all_bytes());
    }
    if blocks > 0 {
        let wav = oxideav_ape::canonical_wav_header(channels, 44100, bits, pcm.len() as u32);
        let wav = [wav.as_slice(), pcm].concat();
        let ape = encode_wav(&wav, level).expect("canonical WAV encodes");
        assert_eq!(
            ApeDecoder::new(&ape).unwrap().decode_all_bytes().unwrap(),
            pcm
        );
    }
});
