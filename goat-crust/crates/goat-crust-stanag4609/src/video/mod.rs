//! Pluggable STANAG 4609 video elementary stream decoder trait and RGBA8 frame container.

use std::fmt;

#[cfg(feature = "openh264")]
pub mod openh264_impl;

#[cfg(feature = "ffmpeg")]
pub mod ffmpeg_impl;

/// Decoded RGBA8 (`4 * width * height` bytes, row-major) video frame ready for UI texture upload.
#[derive(Debug, Clone)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct CodecError(pub String);

impl fmt::Display for CodecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CodecError {}

/// Pluggable stateful STANAG 4609 video Access Unit decoder (`Send`).
pub trait VideoDecoder: Send {
    fn decode_access_unit(
        &mut self,
        video_stream_type: u8,
        annex_b: &[u8],
    ) -> Result<Vec<RgbaFrame>, CodecError>;

    fn flush(&mut self) -> Result<Vec<RgbaFrame>, CodecError>;

    fn reset(&mut self);
}

/// No-op decoder used only when compiled with `--no-default-features` (headless relay mode).
pub struct NoopVideoDecoder;

impl VideoDecoder for NoopVideoDecoder {
    fn decode_access_unit(
        &mut self,
        _video_stream_type: u8,
        _annex_b: &[u8],
    ) -> Result<Vec<RgbaFrame>, CodecError> {
        Ok(Vec::new())
    }

    fn flush(&mut self) -> Result<Vec<RgbaFrame>, CodecError> {
        Ok(Vec::new())
    }

    fn reset(&mut self) {}
}

/// Instantiates the best compiled-in STANAG 4609 `VideoDecoder`:
/// - `ffmpeg` feature if explicitly opted in (supports H.264 `0x1B`, HEVC `0x24`, MPEG-2 `0x02`)
/// - `openh264` zero-OS-dependency bundled decoder by default (supports H.264 `0x1B`)
pub fn create_default_video_decoder() -> Box<dyn VideoDecoder> {
    #[cfg(feature = "ffmpeg")]
    {
        return Box::new(ffmpeg_impl::FfmpegVideoDecoder::new());
    }
    #[cfg(all(not(feature = "ffmpeg"), feature = "openh264"))]
    {
        if let Ok(dec) = openh264_impl::OpenH264VideoDecoder::new() {
            return Box::new(dec);
        }
    }
    #[allow(unreachable_code)]
    Box::new(NoopVideoDecoder)
}

/// Splits an Annex-B byte buffer cleanly into individual NAL units (each retaining its `00 00 01`
/// or `00 00 00 01` start code) without leaving trailing start-code zeros on preceding NALs.
pub fn split_annex_b_nals(buf: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= buf.len() {
        if buf[i] == 0 && buf[i + 1] == 0 {
            if buf[i + 2] == 1 {
                let start = if i > 0 && buf[i - 1] == 0 { i - 1 } else { i };
                if starts.last().copied() != Some(start) {
                    starts.push(start);
                }
                i += 3;
                continue;
            } else if i + 4 <= buf.len() && buf[i + 2] == 0 && buf[i + 3] == 1 {
                starts.push(i);
                i += 4;
                continue;
            }
        }
        i += 1;
    }

    let mut out = Vec::with_capacity(starts.len());
    for (idx, &s) in starts.iter().enumerate() {
        let end = starts.get(idx + 1).copied().unwrap_or(buf.len());
        if end > s {
            out.push(&buf[s..end]);
        }
    }
    out
}
