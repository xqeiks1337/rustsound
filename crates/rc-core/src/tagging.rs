use anyhow::{Result, bail};
use base64::Engine;

/// Encodes a stereo `f32` PCM buffer slice `[start_secs..end_secs]` into a standard 16-bit PCM WAV file
/// (ideal for instant ringtone export from the current track or A-B loop with zero external tools).
pub fn encode_ringtone_wav(
    pcm_stereo_interleaved: &[f32],
    sample_rate: u32,
    start_secs: f64,
    end_secs: f64,
) -> Result<Vec<u8>> {
    let total_frames = pcm_stereo_interleaved.len() / 2;
    if total_frames == 0 || sample_rate == 0 {
        bail!("Аудиобуфер пуст");
    }
    let s_frame = ((start_secs.max(0.0) * sample_rate as f64).round() as usize).min(total_frames);
    let e_frame =
        ((end_secs.max(start_secs + 0.5) * sample_rate as f64).round() as usize).min(total_frames);
    if e_frame <= s_frame {
        bail!("Неверный интервал обрезки рингтона");
    }
    let slice = &pcm_stereo_interleaved[s_frame * 2..e_frame * 2];
    let data_bytes = (slice.len() * 2) as u32;
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let byte_rate: u32 = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    let block_align: u16 = channels * (bits_per_sample / 8);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36u32.saturating_add(data_bytes)).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&byte_rate.to_le_bytes());
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    for &sample in slice {
        let clamped = sample.clamp(-1.0, 1.0);
        let i16_val = (clamped * 32767.0).round() as i16;
        out.extend_from_slice(&i16_val.to_le_bytes());
    }
    Ok(out)
}

/// Builds a standards-compliant `OpusTags` comment packet (RFC 7845) with `TITLE`, `ARTIST`,
/// `ALBUM`, and optional base64 FLAC `METADATA_BLOCK_PICTURE` cover art, and splices it into an
/// Ogg Opus container's second page if present (falls back cleanly to original bytes otherwise).
pub fn inject_ogg_opus_tags(
    ogg: Vec<u8>,
    title: &str,
    artist: &str,
    album: Option<&str>,
    cover_jpeg: Option<&[u8]>,
) -> Vec<u8> {
    if ogg.len() < 64 || &ogg[..4] != b"OggS" {
        return ogg;
    }
    // Locate first page end, then verify second page starts with "OggS" and carries "OpusTags"
    let Some(p1_end) = ogg_page_end(&ogg, 0) else {
        return ogg;
    };
    if p1_end + 27 >= ogg.len() || &ogg[p1_end..p1_end + 4] != b"OggS" {
        return ogg;
    }
    let Some(p2_end) = ogg_page_end(&ogg, p1_end) else {
        return ogg;
    };
    let seg_count = ogg[p1_end + 26] as usize;
    let p2_hdr_len = 27 + seg_count;
    if p1_end + p2_hdr_len + 8 > p2_end
        || &ogg[p1_end + p2_hdr_len..p1_end + p2_hdr_len + 8] != b"OpusTags"
    {
        return ogg;
    }
    // Rewrite only an independent page containing exactly the comment packet.
    // Other layouts may carry audio or packet continuation on the same page.
    let lace = &ogg[p1_end + 27..p1_end + p2_hdr_len];
    if ogg[p1_end + 5] != 0
        || !lace
            .split_last()
            .is_some_and(|(&last, prefix)| last < 255 && prefix.iter().all(|&n| n == 255))
    {
        return ogg;
    }

    let serial = u32::from_le_bytes([
        ogg[p1_end + 14],
        ogg[p1_end + 15],
        ogg[p1_end + 16],
        ogg[p1_end + 17],
    ]);
    let seq = u32::from_le_bytes([
        ogg[p1_end + 18],
        ogg[p1_end + 19],
        ogg[p1_end + 20],
        ogg[p1_end + 21],
    ]);

    let mut comments: Vec<String> = vec![format!("TITLE={title}"), format!("ARTIST={artist}")];
    if let Some(alb) = album.filter(|s| !s.is_empty()) {
        comments.push(format!("ALBUM={alb}"));
    }
    if let Some(jpg) = cover_jpeg.filter(|b| b.len() > 16 && b.len() < 48 * 1024) {
        let mut pic = Vec::with_capacity(32 + 10 + jpg.len());
        pic.extend_from_slice(&3u32.to_be_bytes()); // Front Cover
        let mime = b"image/jpeg";
        pic.extend_from_slice(&(mime.len() as u32).to_be_bytes());
        pic.extend_from_slice(mime);
        pic.extend_from_slice(&0u32.to_be_bytes()); // description
        pic.extend_from_slice(&0u32.to_be_bytes()); // width
        pic.extend_from_slice(&0u32.to_be_bytes()); // height
        pic.extend_from_slice(&0u32.to_be_bytes()); // depth
        pic.extend_from_slice(&0u32.to_be_bytes()); // colors
        pic.extend_from_slice(&(jpg.len() as u32).to_be_bytes());
        pic.extend_from_slice(jpg);
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pic);
        comments.push(format!("METADATA_BLOCK_PICTURE={b64}"));
    }

    let mut packet = Vec::new();
    packet.extend_from_slice(b"OpusTags");
    let vendor = b"Rustsound";
    packet.extend_from_slice(&(vendor.len() as u32).to_le_bytes());
    packet.extend_from_slice(vendor);
    packet.extend_from_slice(&(comments.len() as u32).to_le_bytes());
    for c in &comments {
        let cb = c.as_bytes();
        packet.extend_from_slice(&(cb.len() as u32).to_le_bytes());
        packet.extend_from_slice(cb);
    }

    // Must fit in single Ogg page (<= 65025 bytes) so page sequence numbers of remaining audio pages stay intact!
    if packet.len() > 65000 {
        return ogg;
    }

    let new_p2 = build_ogg_page(&packet, serial, seq);
    let mut out = Vec::with_capacity(p1_end + new_p2.len() + (ogg.len() - p2_end));
    out.extend_from_slice(&ogg[..p1_end]);
    out.extend_from_slice(&new_p2);
    out.extend_from_slice(&ogg[p2_end..]);
    out
}

fn ogg_page_end(data: &[u8], start: usize) -> Option<usize> {
    if start + 27 > data.len() || &data[start..start + 4] != b"OggS" {
        return None;
    }
    let segs = data[start + 26] as usize;
    if start + 27 + segs > data.len() {
        return None;
    }
    let body_len: usize = data[start + 27..start + 27 + segs]
        .iter()
        .map(|&b| b as usize)
        .sum();
    let end = start + 27 + segs + body_len;
    (end <= data.len()).then_some(end)
}

fn build_ogg_page(payload: &[u8], serial: u32, seq: u32) -> Vec<u8> {
    let mut lacing = Vec::new();
    let mut rem = payload.len();
    while rem >= 255 {
        lacing.push(255u8);
        rem -= 255;
    }
    lacing.push(rem as u8);

    let mut page = Vec::with_capacity(27 + lacing.len() + payload.len());
    page.extend_from_slice(b"OggS");
    page.push(0); // version
    page.push(0); // header_type
    page.extend_from_slice(&0u64.to_le_bytes()); // granule_position
    page.extend_from_slice(&serial.to_le_bytes());
    page.extend_from_slice(&seq.to_le_bytes());
    page.extend_from_slice(&0u32.to_le_bytes()); // CRC placeholder at 22..26
    page.push(lacing.len() as u8);
    page.extend_from_slice(&lacing);
    page.extend_from_slice(payload);

    let crc = ogg_crc32(&page);
    page[22..26].copy_from_slice(&crc.to_le_bytes());
    page
}

fn ogg_crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            if (crc & 0x8000_0000) != 0 {
                crc = (crc << 1) ^ 0x04c1_1db7;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ringtone_wav_trims_exact_duration() {
        let sr = 44100u32;
        let pcm = vec![0.25f32; sr as usize * 2 * 4]; // 4 seconds stereo
        let wav = encode_ringtone_wav(&pcm, sr, 1.0, 2.5).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        let expected_data = (1.5 * sr as f64) as usize * 2 * 2;
        assert_eq!(wav.len(), 44 + expected_data);
    }

    #[test]
    fn ogg_opus_tag_injection_preserves_valid_pages() {
        let p1 = build_ogg_page(
            b"OpusHead\x01\x02\x00\x00\x80\xbb\x00\x00\x00\x00\x00",
            42,
            0,
        );
        let p2 = build_ogg_page(b"OpusTags\x04\x00\x00\x00test\x00\x00\x00\x00", 42, 1);
        let p3 = build_ogg_page(b"\x01\x02\x03\x04", 42, 2);
        let mut ogg = Vec::new();
        ogg.extend_from_slice(&p1);
        ogg.extend_from_slice(&p2);
        ogg.extend_from_slice(&p3);

        let tagged = inject_ogg_opus_tags(ogg, "Nightcall", "Kavinsky", Some("OutRun"), None);
        assert!(
            tagged
                .windows(b"TITLE=Nightcall".len())
                .any(|w| w == b"TITLE=Nightcall")
        );
        assert!(
            tagged
                .windows(b"ARTIST=Kavinsky".len())
                .any(|w| w == b"ARTIST=Kavinsky")
        );
        // Verify all 3 pages remain parseable
        let e1 = ogg_page_end(&tagged, 0).unwrap();
        let e2 = ogg_page_end(&tagged, e1).unwrap();
        let e3 = ogg_page_end(&tagged, e2).unwrap();
        assert_eq!(e3, tagged.len());
    }
}
