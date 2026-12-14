//! Zero-OS-dependency STANAG 4609 H.264 (`0x1B`) video decoder and encoder backed by bundled Cisco OpenH264.

use crate::video::{split_annex_b_nals, CodecError, RgbaFrame, VideoDecoder};
use openh264::decoder::{DecodeOptions, Decoder, DecoderConfig, Flush};
use openh264::encoder::{
    BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod,
    RateControlMode, SpsPpsStrategy,
};
use openh264::formats::{RgbSliceU8, YUVBuffer, YUVSource};
use openh264::OpenH264API;

pub struct OpenH264VideoDecoder {
    decoder: Decoder,
}

impl OpenH264VideoDecoder {
    pub fn new() -> Result<Self, CodecError> {
        let cfg = DecoderConfig::new()
            .debug(false)
            .flush_after_decode(Flush::NoFlush);
        let decoder = Decoder::with_api_config(OpenH264API::from_source(), cfg)
            .map_err(|e| CodecError(format!("OpenH264 decoder init failed: {e}")))?;
        Ok(Self { decoder })
    }
}

impl VideoDecoder for OpenH264VideoDecoder {
    fn decode_access_unit(
        &mut self,
        video_stream_type: u8,
        annex_b: &[u8],
    ) -> Result<Vec<RgbaFrame>, CodecError> {
        if annex_b.is_empty() {
            return Ok(Vec::new());
        }
        if video_stream_type != 0x1B {
            return Err(CodecError(format!(
                "Stream type 0x{video_stream_type:02X} requires compiling with --features ffmpeg (default zero-dep build supports H.264 0x1B)"
            )));
        }

        let mut frames = Vec::new();
        let opts = DecodeOptions::new().flush_after_decode(Flush::NoFlush);
        for nal in split_annex_b_nals(annex_b) {
            // Cisco OpenH264's internal `ParseVui` HRD parser (`BsGetUe`) rejects valid ITU-T H.264
            // SPS NALs whose HRD `bit_rate_value_minus1` / `cpb_size_value_minus1` has >= 16 leading
            // Exp-Golomb zero bits (common in FFmpeg/x264 CBR STANAG 4609 streams such as `fmv-sim`
            // recordings). Because OpenH264 ignores VUI HRD/timing for pixel output anyway, stripping
            // VUI from a private copy of SPS NALs preserves exact cropping/geometry and prevents
            // `dsBitstreamError` without mutating wire MPEG-TS packets.
            let sanitized_sps = sanitize_h264_sps_vui_for_openh264(nal);
            let nal_to_decode = sanitized_sps.as_deref().unwrap_or(nal);
            if let Ok(Some(yuv)) = self.decoder.decode_with_options(nal_to_decode, opts.clone()) {
                let (w, h) = yuv.dimensions();
                if w > 0 && h > 0 {
                    let mut rgba = vec![0u8; yuv.rgba8_len()];
                    yuv.write_rgba8(&mut rgba);
                    frames.push(RgbaFrame {
                        width: w as u32,
                        height: h as u32,
                        rgba,
                    });
                }
            }
        }
        Ok(frames)
    }

    fn flush(&mut self) -> Result<Vec<RgbaFrame>, CodecError> {
        let mut out = Vec::new();
        if let Ok(rem) = self.decoder.flush_remaining() {
            for yuv in rem {
                let (w, h) = yuv.dimensions();
                if w > 0 && h > 0 {
                    let mut rgba = vec![0u8; yuv.rgba8_len()];
                    yuv.write_rgba8(&mut rgba);
                    out.push(RgbaFrame {
                        width: w as u32,
                        height: h as u32,
                        rgba,
                    });
                }
            }
        }
        Ok(out)
    }

    fn reset(&mut self) {
        if let Ok(fresh) = Self::new() {
            self.decoder = fresh.decoder;
        }
    }
}

/// Stateful zero-OS-dependency H.264 Annex-B encoder for synthetic STANAG 4609 `.ts` generation.
pub struct OpenH264VideoEncoder {
    encoder: Encoder,
    width: usize,
    height: usize,
}

impl OpenH264VideoEncoder {
    pub fn new(width: usize, height: usize, fps: u32, bitrate_bps: u32) -> Result<Self, CodecError> {
        let cfg = EncoderConfig::new()
            .bitrate(BitRate::from_bps(bitrate_bps))
            .max_frame_rate(FrameRate::from_hz(fps.max(1) as f32))
            .rate_control_mode(RateControlMode::Off)
            .sps_pps_strategy(SpsPpsStrategy::ConstantId)
            .complexity(Complexity::Low)
            .skip_frames(false)
            .intra_frame_period(IntraFramePeriod::from_num_frames(fps.max(1)))
            .debug(false);
        let encoder = Encoder::with_api_config(OpenH264API::from_source(), cfg)
            .map_err(|e| CodecError(format!("OpenH264 encoder init failed: {e}")))?;
        Ok(Self {
            encoder,
            width,
            height,
        })
    }

    /// Encodes a packed RGB8 (`3 * width * height`) image into `(is_idr_keyframe, annex_b_bytes)`.
    pub fn encode_rgb8(&mut self, rgb8: &[u8], force_idr: bool) -> Result<(bool, Vec<u8>), CodecError> {
        if force_idr {
            self.encoder.force_intra_frame();
        }
        let src = RgbSliceU8::new(rgb8, (self.width, self.height));
        let yuv = YUVBuffer::from_rgb_source(src);
        let bs = self
            .encoder
            .encode(&yuv)
            .map_err(|e| CodecError(format!("OpenH264 encode failed: {e}")))?;
        let is_idr = matches!(bs.frame_type(), FrameType::IDR | FrameType::I);
        Ok((is_idr, bs.to_vec()))
    }
}

struct RbspBitReader<'a> {
    data: &'a [u8],
    bit_pos: usize,
}

impl<'a> RbspBitReader<'a> {
    fn read_bit(&mut self) -> Option<u32> {
        let byte_idx = self.bit_pos / 8;
        if byte_idx >= self.data.len() {
            return None;
        }
        let bit = (self.data[byte_idx] >> (7 - (self.bit_pos % 8))) & 1;
        self.bit_pos += 1;
        Some(bit as u32)
    }

    fn read_bits(&mut self, n: usize) -> Option<u32> {
        if n > 32 {
            return None;
        }
        let mut val = 0u32;
        for _ in 0..n {
            val = (val << 1) | self.read_bit()?;
        }
        Some(val)
    }

    fn read_ue(&mut self) -> Option<u32> {
        let mut zeros = 0usize;
        while self.read_bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        if zeros == 0 {
            Some(0)
        } else {
            let suffix = self.read_bits(zeros)?;
            ((1u64 << zeros) + (suffix as u64) - 1).try_into().ok()
        }
    }

    fn read_se(&mut self) -> Option<i32> {
        let code_num = self.read_ue()?;
        let mag = ((code_num as u64 + 1) / 2) as i64;
        let signed = if code_num % 2 == 1 { mag } else { -mag };
        signed.try_into().ok()
    }
}

fn skip_scaling_list(br: &mut RbspBitReader<'_>, size: usize) -> Option<()> {
    let mut last_scale = 8i32;
    let mut next_scale = 8i32;
    for _ in 0..size {
        if next_scale != 0 {
            let delta = br.read_se()?;
            next_scale = (last_scale + delta + 256).rem_euclid(256);
        }
        last_scale = if next_scale == 0 { last_scale } else { next_scale };
    }
    Some(())
}

/// Parses an Annex-B H.264 SPS (`nal_unit_type == 7`) up to `vui_parameters_present_flag` per
/// ITU-T H.264 Section 7.3.2.1.1 and, if `vui_parameters_present_flag == 1`, returns a valid
/// Annex-B SPS with `vui_parameters_present_flag = 0` and `rbsp_trailing_bits()` while keeping
/// all profile, level, reference frame, macroblock geometry, and cropping fields intact.
pub(crate) fn sanitize_h264_sps_vui_for_openh264(nal: &[u8]) -> Option<Vec<u8>> {
    let hdr_off = if nal.starts_with(&[0x00, 0x00, 0x00, 0x01]) {
        4usize
    } else if nal.starts_with(&[0x00, 0x00, 0x01]) {
        3usize
    } else {
        return None;
    };
    if nal.len() <= hdr_off + 4 {
        return None;
    }
    let nal_hdr = nal[hdr_off];
    if (nal_hdr & 0x80) != 0 || (nal_hdr & 0x1F) != 7 {
        return None;
    }

    // Remove trailing Annex-B zero padding and unescape 0x00 0x00 0x03 -> 0x00 0x00 RBSP
    let mut ebsp_end = nal.len();
    while ebsp_end > hdr_off + 1 && nal[ebsp_end - 1] == 0x00 {
        ebsp_end -= 1;
    }
    let ebsp = &nal[hdr_off + 1..ebsp_end];
    let mut rbsp = Vec::with_capacity(ebsp.len());
    let mut i = 0usize;
    while i < ebsp.len() {
        if i + 2 < ebsp.len()
            && ebsp[i] == 0x00
            && ebsp[i + 1] == 0x00
            && ebsp[i + 2] == 0x03
            && (i + 3 == ebsp.len() || ebsp[i + 3] <= 0x03)
        {
            rbsp.push(0x00);
            rbsp.push(0x00);
            i += 3;
        } else {
            rbsp.push(ebsp[i]);
            i += 1;
        }
    }

    let mut br = RbspBitReader {
        data: &rbsp,
        bit_pos: 0,
    };
    let profile_idc = br.read_bits(8)?;
    let _constraints = br.read_bits(8)?;
    let _level_idc = br.read_bits(8)?;
    let _sps_id = br.read_ue()?;

    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format_idc = br.read_ue()?;
        if chroma_format_idc == 3 {
            let _separate_colour_plane = br.read_bit()?;
        }
        let _bit_depth_luma = br.read_ue()?;
        let _bit_depth_chroma = br.read_ue()?;
        let _qpprime_bypass = br.read_bit()?;
        let seq_scaling_matrix_present = br.read_bit()?;
        if seq_scaling_matrix_present == 1 {
            let list_count = if chroma_format_idc != 3 { 8usize } else { 12usize };
            for idx in 0..list_count {
                if br.read_bit()? == 1 {
                    skip_scaling_list(&mut br, if idx < 6 { 16 } else { 64 })?;
                }
            }
        }
    }

    let _log2_max_frame_num = br.read_ue()?;
    let poc_type = br.read_ue()?;
    if poc_type == 0 {
        let _log2_max_poc_lsb = br.read_ue()?;
    } else if poc_type == 1 {
        let _delta_always_zero = br.read_bit()?;
        let _off_non_ref = br.read_se()?;
        let _off_top_bot = br.read_se()?;
        let num_ref_in_cycle = br.read_ue()?;
        if num_ref_in_cycle > 256 {
            return None;
        }
        for _ in 0..num_ref_in_cycle {
            let _ = br.read_se()?;
        }
    } else if poc_type > 2 {
        return None;
    }

    let _max_num_ref_frames = br.read_ue()?;
    let _gaps_allowed = br.read_bit()?;
    let _pic_width_mbs = br.read_ue()?;
    let _pic_height_map_units = br.read_ue()?;
    let frame_mbs_only = br.read_bit()?;
    if frame_mbs_only == 0 {
        let _mbaff = br.read_bit()?;
    }
    let _direct_8x8 = br.read_bit()?;
    let frame_cropping = br.read_bit()?;
    if frame_cropping == 1 {
        let _crop_l = br.read_ue()?;
        let _crop_r = br.read_ue()?;
        let _crop_t = br.read_ue()?;
        let _crop_b = br.read_ue()?;
    }

    let vui_flag_bit = br.bit_pos;
    let vui_present = br.read_bit()?;
    if vui_present == 0 {
        return None;
    }

    // Copy bits [0..vui_flag_bit], write vui_parameters_present_flag = 0, then rbsp_stop_one_bit = 1
    let full_bytes = vui_flag_bit / 8;
    let rem_bits = vui_flag_bit % 8;
    let mut new_rbsp = Vec::with_capacity(full_bytes + 2);
    new_rbsp.extend_from_slice(&rbsp[..full_bytes]);
    let mut tail_byte = if rem_bits > 0 {
        rbsp[full_bytes] & (0xFFu8 << (8 - rem_bits))
    } else {
        0u8
    };
    // bit `rem_bits` is 0 (vui_parameters_present_flag = 0); bit `rem_bits + 1` is 1 (rbsp_stop_one_bit)
    if rem_bits + 1 < 8 {
        tail_byte |= 1u8 << (7 - (rem_bits + 1));
        new_rbsp.push(tail_byte);
    } else {
        new_rbsp.push(tail_byte);
        new_rbsp.push(0x80);
    }

    // Re-escape RBSP -> Annex-B EBSP with 4-byte start code
    let mut out = Vec::with_capacity(5 + new_rbsp.len() + 4);
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x01, nal_hdr]);
    let mut zero_run = 0usize;
    for &b in &new_rbsp {
        if zero_run >= 2 && b <= 0x03 {
            out.push(0x03);
            zero_run = 0;
        }
        out.push(b);
        if b == 0x00 {
            zero_run += 1;
        } else {
            zero_run = 0;
        }
    }
    Some(out)
}
