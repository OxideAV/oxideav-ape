//! Minimal command-line front end over the crate's standalone API,
//! used for local interoperability measurements (see the README's
//! "Measured interoperability" section).
//!
//! ```text
//! apetool decode <in.ape> <out.pcm>     # raw interleaved PCM, stored byte order
//! apetool encode <in.wav> <out.ape> <level 1000..5000>
//! apetool info   <in.ape>
//! ```

use oxideav_ape::{ApeDecoder, CompressionLevel, FileInfo, encode_wav};
use std::process::ExitCode;

fn run(args: &[String]) -> Result<(), String> {
    match args {
        [cmd, input, output] if cmd == "decode" => {
            let data = std::fs::read(input).map_err(|e| e.to_string())?;
            // A file named on the command line is trusted input: lift
            // the default input-proportional output limit.
            let dec = ApeDecoder::new(&data)
                .map_err(|e| e.to_string())?
                .with_output_limit(u64::MAX);
            let pcm = dec.decode_all_bytes().map_err(|e| e.to_string())?;
            std::fs::write(output, pcm).map_err(|e| e.to_string())
        }
        [cmd, input, output, level] if cmd == "encode" => {
            let wav = std::fs::read(input).map_err(|e| e.to_string())?;
            let code: u16 = level.parse().map_err(|_| "bad level".to_string())?;
            let level = CompressionLevel::from_u16(code).map_err(|e| e.to_string())?;
            let ape = encode_wav(&wav, level).map_err(|e| e.to_string())?;
            std::fs::write(output, ape).map_err(|e| e.to_string())
        }
        [cmd, input] if cmd == "info" => {
            let data = std::fs::read(input).map_err(|e| e.to_string())?;
            let info = FileInfo::parse(&data).map_err(|e| e.to_string())?;
            println!(
                "version={} level={} channels={} rate={} bits={} blocks_per_frame={} final_frame_blocks={} total_frames={} total_blocks={}",
                info.version,
                info.compression_level.as_u16(),
                info.channels,
                info.sample_rate,
                info.bits_per_sample,
                info.blocks_per_frame,
                info.final_frame_blocks,
                info.total_frames,
                info.total_blocks()
            );
            Ok(())
        }
        _ => Err("usage: apetool decode <in.ape> <out.pcm> | encode <in.wav> <out.ape> <level> | info <in.ape>".into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("apetool: {e}");
            ExitCode::FAILURE
        }
    }
}
