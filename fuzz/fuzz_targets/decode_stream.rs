#![no_main]
//! Arbitrary bytes through every decode entry point: the standalone
//! whole-file decoder, the registry demuxer feeding the frame-packet
//! decoder, and the whole-file packet decoder. Output is held to a
//! small limit so a few bytes of flagged silence cannot stall the run.

use libfuzzer_sys::fuzz_target;
use oxideav_ape::{ApeDecoder, FrameDecode};
use oxideav_core::{
    CodecId, CodecParameters, DecoderLimits, Frame, NullCodecResolver, Packet, TimeBase,
};
use std::io::Cursor;

const LIMIT: u64 = 4 << 20;
const MAX_FRAMES: u32 = 6;

fuzz_target!(|data: &[u8]| {
    if let Ok(dec) = ApeDecoder::new(data) {
        let dec = dec.with_output_limit(LIMIT);
        let _ = dec.audio_region();
        let _ = dec.decode_all_bytes();
        let frames = dec.frame_count();
        for index in (0..frames.min(MAX_FRAMES)).chain([frames - 1, frames, u32::MAX]) {
            let _ = dec.frame_bytes(index);
            let _ = dec.frame_residuals(index);
            let _ = dec.verify_frame_crc(index, data);
            match dec.decode_frame(index) {
                Ok(FrameDecode::Pcm(pcm)) => {
                    // Whatever decodes has the header's shape.
                    assert_eq!(pcm.len(), usize::from(dec.info().channels));
                    let blocks = dec.info().frame_blocks(index).unwrap() as usize;
                    assert!(pcm.iter().all(|c| c.len() == blocks));
                }
                Ok(_) | Err(_) => {}
            }
            if let Ok(bytes) = dec.decode_frame_bytes(index) {
                // A frame that passes its CRC decodes the same way
                // through the per-channel path.
                let pcm = dec.decode_frame_pcm(index).unwrap();
                let again =
                    oxideav_ape::interleave_pcm_bytes(&pcm, dec.info().bits_per_sample).unwrap();
                assert_eq!(bytes, again);
            }
        }
    }

    // Registry demuxer -> frame-packet decoder, with a seek in between.
    let limits = DecoderLimits::default().with_max_alloc_bytes_per_frame(LIMIT);
    if let Ok(mut demux) = oxideav_ape::container::open_demuxer(
        Box::new(Cursor::new(data.to_vec())),
        &NullCodecResolver,
    ) {
        let mut params = demux.streams()[0].params.clone();
        params.limits = limits;
        let _ = demux.duration_micros();
        if let Ok(mut dec) = oxideav_ape::make_decoder(&params) {
            let seek_to = data.first().map_or(0, |&b| i64::from(b) * 997);
            for round in 0..2 {
                for _ in 0..MAX_FRAMES {
                    let Ok(packet) = demux.next_packet() else {
                        break;
                    };
                    let _ = dec.send_packet(&packet);
                    let _ = dec.receive_frame();
                }
                if round == 0 {
                    let _ = demux.seek_to(0, seek_to);
                    let _ = dec.reset();
                }
            }
        }
    }

    // Whole-file packet contract, split across two packets.
    let mut params = CodecParameters::audio(CodecId::new("ape"));
    params.limits = limits;
    let mut dec = oxideav_ape::make_decoder(&params).unwrap();
    let mid = data.len() / 2;
    for part in [&data[..mid], &data[mid..]] {
        let _ = dec.send_packet(&Packet::new(0, TimeBase::new(1, 44100), part.to_vec()));
        let _ = dec.receive_frame();
    }
    let _ = dec.flush();
    for _ in 0..MAX_FRAMES {
        match dec.receive_frame() {
            Ok(Frame::Audio(a)) => assert_eq!(a.data.len(), 1),
            Ok(_) => {}
            Err(_) => break,
        }
    }
});
