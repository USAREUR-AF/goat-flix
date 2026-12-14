//! PTS-paced STANAG 4609 `.ts` file reader and seamless loop controller.

use crate::demux::{decode_pts_33, TS_PACKET_SIZE, TS_SYNC_BYTE};
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

/// Streams `ts_file` in 1316-byte (`7 * 188`) chunks, pacing delivery using embedded 90 kHz video PES PTS
/// (with ~4 Mbps nominal byte-rate fallback when PTS is absent) and optional looping.
pub fn stream_ts_file<F, S, P>(
    ts_file: &Path,
    stream_id_hint: Option<&str>,
    speed_multiplier: f64,
    loop_forever: bool,
    mut stop_signal: S,
    mut on_chunk: F,
    mut on_pass_end_flush: impl FnMut(&str),
    mut on_progress: P,
) -> io::Result<()>
where
    F: FnMut(&str, &[u8]),
    S: FnMut() -> bool,
    P: FnMut(&str),
{
    if !ts_file.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("STANAG 4609 .ts file not found: {}", ts_file.display()),
        ));
    }
    let sid = stream_id_hint
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            ts_file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("UAS")
                .to_string()
        });
    let file_name = ts_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("stream.ts");

    let mut pass = 0u64;
    loop {
        pass += 1;
        on_progress(&format!("Streaming '{file_name}' (pass {pass})..."));
        stream_single_pass(ts_file, &sid, speed_multiplier, &mut stop_signal, &mut on_chunk)?;
        on_pass_end_flush(&sid);
        if !loop_forever || stop_signal() {
            break;
        }
        sleep_interruptibly(Duration::from_millis(150), &mut stop_signal);
        if stop_signal() {
            break;
        }
    }
    Ok(())
}

fn stream_single_pass<F, S>(
    ts_file: &Path,
    stream_id: &str,
    speed_multiplier: f64,
    stop_signal: &mut S,
    on_chunk: &mut F,
) -> io::Result<()>
where
    F: FnMut(&str, &[u8]),
    S: FnMut() -> bool,
{
    let mut file = File::open(ts_file)?;
    let mut buf = [0u8; 7 * TS_PACKET_SIZE]; // standard 1316-byte STANAG UDP/TS payload
    let mut start_wall = Instant::now();
    let mut first_pts_90k: Option<i64> = None;
    let mut last_pts_90k: Option<i64> = None;
    let mut bytes_sent_in_pass: u64 = 0;

    loop {
        let n = file.read(&mut buf)?;
        if n == 0 || stop_signal() {
            return Ok(());
        }
        let chunk = &buf[..n];
        if speed_multiplier > 0.0 {
            if let Some(pkt_pts) = scan_chunk_pts_90k(chunk) {
                let reset_anchor = match (first_pts_90k, last_pts_90k) {
                    (None, _) => true,
                    (Some(_), Some(last)) if pkt_pts < last - 45_000 => true,
                    _ => false,
                };
                if reset_anchor {
                    first_pts_90k = Some(pkt_pts);
                    start_wall = Instant::now();
                }
                last_pts_90k = Some(pkt_pts);
                let first = first_pts_90k.unwrap_or(pkt_pts);
                let media_elapsed_sec = ((pkt_pts - first).max(0) as f64) / 90_000.0;
                let target_sec = media_elapsed_sec / speed_multiplier;
                let actual_sec = start_wall.elapsed().as_secs_f64();
                let diff_ms = ((target_sec - actual_sec) * 1000.0) as i64;
                if (3..2_500).contains(&diff_ms) {
                    sleep_interruptibly(Duration::from_millis(diff_ms as u64), stop_signal);
                }
            } else if first_pts_90k.is_none() {
                let nominal_bps = 500_000.0 * speed_multiplier;
                let target_sec = (bytes_sent_in_pass as f64) / nominal_bps;
                let actual_sec = start_wall.elapsed().as_secs_f64();
                let diff_ms = ((target_sec - actual_sec) * 1000.0) as i64;
                if (4..500).contains(&diff_ms) {
                    sleep_interruptibly(Duration::from_millis(diff_ms as u64), stop_signal);
                }
            }
        }
        on_chunk(stream_id, chunk);
        bytes_sent_in_pass += n as u64;
    }
}

fn scan_chunk_pts_90k(buf: &[u8]) -> Option<i64> {
    let mut p = 0usize;
    while p + TS_PACKET_SIZE <= buf.len() {
        if buf[p] == TS_SYNC_BYTE {
            let b1 = buf[p + 1];
            let b3 = buf[p + 3];
            let pusi = (b1 & 0x40) != 0;
            if pusi {
                let afc = (b3 >> 4) & 0x03;
                if afc != 2 {
                    let mut off = p + 4;
                    if afc == 3 {
                        off += 1 + (buf[off] as usize);
                    }
                    if off + 14 <= p + TS_PACKET_SIZE && buf[off..off + 3] == [0x00, 0x00, 0x01] {
                        let stream_id = buf[off + 3];
                        if (0xE0..=0xEF).contains(&stream_id) {
                            let flags2 = buf[off + 7];
                            let hdr_len = buf[off + 8];
                            if (flags2 & 0x80) != 0 && hdr_len >= 5 {
                                return Some(decode_pts_33(&buf[off + 9..off + 14]));
                            }
                        }
                    }
                }
            }
        }
        p += TS_PACKET_SIZE;
    }
    None
}

fn sleep_interruptibly<S: FnMut() -> bool>(total: Duration, stop_signal: &mut S) {
    let deadline = Instant::now() + total;
    while Instant::now() < deadline {
        if stop_signal() {
            return;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(20)));
    }
}
