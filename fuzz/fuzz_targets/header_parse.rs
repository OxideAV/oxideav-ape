#![no_main]
//! Header / tail parsing and every derived accessor, over arbitrary
//! bytes. Nothing here may panic, overflow or allocate out of
//! proportion to the input.

use libfuzzer_sys::fuzz_target;
use oxideav_ape::header::HeaderPrefix;
use oxideav_ape::{FileInfo, FramePacket, StreamConfig, StreamHeader, WavSplit};

fuzz_target!(|data: &[u8]| {
    let _ = HeaderPrefix::parse(data);
    let _ = StreamConfig::from_bytes(data);
    let _ = WavSplit::parse(data);
    let _ = StreamHeader::parse(data);
    let _ = FramePacket::parse(data);
    let _ = oxideav_ape::is_ape_magic(data);

    // The walk at the located magic and at every small explicit junk
    // offset (the caller-supplied-offset entry point).
    for junk in 0..data.len().min(8) {
        let _ = FileInfo::parse_at(data, junk);
    }
    let _ = FileInfo::parse_at(data, usize::MAX);
    let Ok(info) = FileInfo::parse(data) else {
        return;
    };

    // A parsed header describes a stream: the invariants callers rely
    // on hold, and every accessor is total.
    assert!(info.sample_rate > 0);
    assert!((1..=32).contains(&info.channels));
    assert!(matches!(info.bits_per_sample, 8 | 16 | 24 | 32));
    assert!(info.total_frames >= 1);
    assert!(info.blocks_per_frame >= 1);
    assert!(info.final_frame_blocks <= info.blocks_per_frame);
    assert!(info.seek_table.len() >= info.total_frames as usize);
    assert!(info.audio_data_offset <= data.len());
    assert!(info.audio_data_end() >= info.audio_data_offset as u64);
    assert_eq!(info.data_len(), data.len());

    let total = info.total_blocks();
    assert!(total <= u64::from(info.total_frames) * u64::from(info.blocks_per_frame));
    let _ = info.duration_micros().expect("sample rate is non-zero");
    let _ = info.pcm_bytes();
    let _ = info.block_align();
    let _ = info.bytes_per_sample();
    let _ = info.wav_header_bytes();

    // Frame geometry: ranges are ordered, inside the declared payload,
    // and consecutive; out-of-range indices are errors.
    let probe = [0, 1, info.total_frames / 2, info.total_frames - 1];
    let mut last_end = None;
    for index in probe {
        if index >= info.total_frames {
            continue;
        }
        let (start, end) = info.frame_byte_range(index).unwrap();
        assert!(start >= info.audio_data_offset as u64);
        assert!(end >= start);
        let rel = info.frame_offset_in_audio(index).unwrap();
        assert_eq!(info.audio_data_offset as u64 + rel, start);
        assert!(info.frame_blocks(index).unwrap() <= info.blocks_per_frame);
        let first = info.frame_first_block(index).unwrap();
        if info.frame_blocks(index).unwrap() > 0 {
            assert_eq!(info.locate_block(first), Some((index, 0)));
        }
        last_end = Some(end);
    }
    if info.descriptor.is_some() {
        assert!(last_end.unwrap() <= info.audio_data_end());
    }
    assert!(info.frame_byte_range(info.total_frames).is_err());
    assert!(info.frame_blocks(u32::MAX).is_err());
    assert!(info.frame_offset_in_audio(info.total_frames).is_err());
    assert!(info.frame_first_block(info.total_frames).is_err());
    assert_eq!(info.locate_block(total), None);
    assert_eq!(info.locate_block(u64::MAX), None);

    // The stream-header record round-trips.
    let header = StreamHeader::from_info(&info);
    assert_eq!(StreamHeader::parse(&header.encode()).unwrap(), Some(header));
});
