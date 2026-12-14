//! Opt-in FFmpeg (`--features ffmpeg`) video decoder supporting H.264 (`0x1B`), H.265/HEVC (`0x24`), and MPEG-2 (`0x02`).

use crate::video::{CodecError, RgbaFrame, VideoDecoder};
use ffmpeg_next::codec::{self, Id};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::software::scaling::{context::Context as SwsContext, flag::Flags};
use ffmpeg_next::util::frame::video::Video as AvVideoFrame;
use ffmpeg_next::Packet;

pub struct FfmpegVideoDecoder {
    active_stream_type: Option<u8>,
    decoder: Option<codec::decoder::Video>,
    sws: Option<SwsContext>,
    last_dims: (u32, u32, Pixel),
}

// Safety: `FfmpegVideoDecoder` owns its `AVCodecContext` and `SwsContext` exclusively and is never aliased across threads concurrently (`&mut self`).
unsafe impl Send for FfmpegVideoDecoder {}

impl Default for FfmpegVideoDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FfmpegVideoDecoder {
    pub fn new() -> Self {
        let _ = ffmpeg_next::init();
        Self {
            active_stream_type: None,
            decoder: None,
            sws: None,
            last_dims: (0, 0, Pixel::NONE),
        }
    }

    fn open_codec(&mut self, stream_type: u8) -> Result<(), CodecError> {
        self.reset();
        let codec_id = match stream_type {
            0x24 => Id::HEVC,
            0x02 => Id::MPEG2VIDEO,
            _ => Id::H264,
        };
        let codec = codec::decoder::find(codec_id)
            .ok_or_else(|| CodecError(format!("FFmpeg decoder not found for {codec_id:?}")))?;
        let ctx = codec::context::Context::new_with_codec(codec);
        let dec = ctx
            .decoder()
            .video()
            .map_err(|e| CodecError(format!("FFmpeg video decoder open failed: {e}")))?;
        self.decoder = Some(dec);
        self.active_stream_type = Some(stream_type);
        Ok(())
    }

    fn drain_frames(&mut self) -> Result<Vec<RgbaFrame>, CodecError> {
        let Some(dec) = self.decoder.as_mut() else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let mut decoded = AvVideoFrame::empty();
        while dec.receive_frame(&mut decoded).is_ok() {
            let w = decoded.width();
            let h = decoded.height();
            let fmt = decoded.format();
            if w == 0 || h == 0 || fmt == Pixel::NONE {
                continue;
            }
            if self.sws.is_none() || self.last_dims != (w, h, fmt) {
                self.sws = Some(
                    SwsContext::get(fmt, w, h, Pixel::RGBA, w, h, Flags::BILINEAR)
                        .map_err(|e| CodecError(format!("sws_getContext failed: {e}")))?,
                );
                self.last_dims = (w, h, fmt);
            }
            let mut rgba_frame = AvVideoFrame::empty();
            self.sws
                .as_mut()
                .unwrap()
                .run(&decoded, &mut rgba_frame)
                .map_err(|e| CodecError(format!("sws_scale failed: {e}")))?;

            let stride = rgba_frame.stride(0);
            let src = rgba_frame.data(0);
            let row_bytes = (w as usize) * 4;
            let mut rgba = Vec::with_capacity(row_bytes * (h as usize));
            if stride == row_bytes {
                rgba.extend_from_slice(&src[..row_bytes * (h as usize)]);
            } else {
                for r in 0..(h as usize) {
                    let start = r * stride;
                    rgba.extend_from_slice(&src[start..start + row_bytes]);
                }
            }
            out.push(RgbaFrame {
                width: w,
                height: h,
                rgba,
            });
        }
        Ok(out)
    }
}

impl VideoDecoder for FfmpegVideoDecoder {
    fn decode_access_unit(
        &mut self,
        video_stream_type: u8,
        annex_b: &[u8],
    ) -> Result<Vec<RgbaFrame>, CodecError> {
        if annex_b.is_empty() {
            return Ok(Vec::new());
        }
        if self.active_stream_type != Some(video_stream_type) || self.decoder.is_none() {
            self.open_codec(video_stream_type)?;
        }
        let pkt = Packet::copy(annex_b);
        if let Some(dec) = self.decoder.as_mut() {
            let _ = dec.send_packet(&pkt);
        }
        self.drain_frames()
    }

    fn flush(&mut self) -> Result<Vec<RgbaFrame>, CodecError> {
        if let Some(dec) = self.decoder.as_mut() {
            let _ = dec.send_eof();
        }
        let out = self.drain_frames()?;
        if let Some(dec) = self.decoder.as_mut() {
            dec.flush();
        }
        Ok(out)
    }

    fn reset(&mut self) {
        self.sws = None;
        self.decoder = None;
        self.active_stream_type = None;
        self.last_dims = (0, 0, Pixel::NONE);
    }
}
