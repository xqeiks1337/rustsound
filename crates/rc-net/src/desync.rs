use crate::config::DesyncStrategy;
use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::Sleep;

/// Locates the exact byte range `(host_start, host_end)` of the SNI hostname inside a TLS `ClientHello`.
pub fn find_sni_range(buf: &[u8]) -> Option<(usize, usize)> {
    // TLS Record Header (5) + Handshake Header (4) + Version (2) + Random (32) = 43
    if buf.len() < 44 {
        return None;
    }
    // ContentType = Handshake (0x16), LegacyVersion = TLS 1.x (0x03, 0x00..=0x04)
    if buf[0] != 0x16 || buf[1] != 0x03 {
        return None;
    }
    // HandshakeType = ClientHello (0x01)
    if buf[5] != 0x01 {
        return None;
    }

    let mut pos = 5 + 4 + 2 + 32; // after Random
    if pos >= buf.len() {
        return None;
    }

    // Session ID
    let session_id_len = buf[pos] as usize;
    pos += 1 + session_id_len;
    if pos + 2 > buf.len() {
        return None;
    }

    // Cipher Suites
    let cipher_suites_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos += 2 + cipher_suites_len;
    if pos + 1 > buf.len() {
        return None;
    }

    // Compression Methods
    let compression_len = buf[pos] as usize;
    pos += 1 + compression_len;
    if pos + 2 > buf.len() {
        return None;
    }

    // Extensions Length
    let ext_total_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total_len).min(buf.len());

    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let ext_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        let data_start = pos + 4;
        let data_end = (data_start + ext_len).min(ext_end);

        // Extension 0x0000 = server_name (SNI)
        if ext_type == 0x0000 && data_start + 5 <= data_end {
            let name_len = u16::from_be_bytes([buf[data_start + 3], buf[data_start + 4]]) as usize;
            let host_start = data_start + 5;
            let host_end = (host_start + name_len).min(data_end);
            if host_end > host_start + 2 {
                return Some((host_start, host_end));
            }
        }
        pos = data_end;
    }

    None
}

/// Locates the exact byte range `(ext_start, ext_end)` of the TLS 1.3 `key_share` (`0x0033`) extension
/// inside a TLS `ClientHello` record (including its 4-byte extension header).
pub fn find_key_share_range(buf: &[u8]) -> Option<(usize, usize)> {
    if buf.len() < 44 || buf[0] != 0x16 || buf[1] != 0x03 || buf[5] != 0x01 {
        return None;
    }
    let mut pos = 5 + 4 + 2 + 32;
    if pos >= buf.len() {
        return None;
    }
    let session_id_len = buf[pos] as usize;
    pos += 1 + session_id_len;
    if pos + 2 > buf.len() {
        return None;
    }
    let cipher_suites_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos += 2 + cipher_suites_len;
    if pos + 1 > buf.len() {
        return None;
    }
    let compression_len = buf[pos] as usize;
    pos += 1 + compression_len;
    if pos + 2 > buf.len() {
        return None;
    }
    let ext_total_len = u16::from_be_bytes([buf[pos], buf[pos + 1]]) as usize;
    pos += 2;
    let ext_end = (pos + ext_total_len).min(buf.len());
    while pos + 4 <= ext_end {
        let ext_type = u16::from_be_bytes([buf[pos], buf[pos + 1]]);
        let ext_len = u16::from_be_bytes([buf[pos + 2], buf[pos + 3]]) as usize;
        let data_end = (pos + 4 + ext_len).min(ext_end);
        if ext_type == 0x0033 && data_end > pos + 4 {
            return Some((pos, data_end));
        }
        pos = data_end;
    }
    None
}

/// Locates the midpoint of the second-level domain (SLD) inside `(host_start, host_end)`,
/// matching `zapret2`'s `midsld` split semantics (e.g. inside `soundcloud` in `api-v2.soundcloud.com`).
pub fn find_midsld_offset(buf: &[u8], host_start: usize, host_end: usize) -> usize {
    let fallback = host_start + (host_end.saturating_sub(host_start)) / 2;
    if host_end <= host_start || host_end > buf.len() {
        return fallback;
    }
    let host = &buf[host_start..host_end];
    let dots: Vec<usize> = host
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| (b == b'.').then_some(i))
        .collect();
    let (sld_start, sld_end) = match dots.as_slice() {
        [] => (0, host.len()),
        [d] => (0, *d),
        [.., prev, last] => (*prev + 1, *last),
    };
    if sld_end <= sld_start + 1 {
        return fallback;
    }
    host_start + sld_start + (sld_end - sld_start) / 2
}

/// Locates exact byte offsets inside a TLS `ClientHello` record:
/// returns `Some((record_split, sni_mid_split))` where `sni_mid_split` lies right inside
/// the SNI hostname (`0x0000` extension) so DPI cannot read the full domain from a single segment.
pub fn find_sni_split_offsets(buf: &[u8]) -> Option<(usize, usize)> {
    if buf.len() < 44 || buf[0] != 0x16 || buf[1] != 0x03 || buf[5] != 0x01 {
        return None;
    }
    if let Some((host_start, host_end)) = find_sni_range(buf) {
        let sni_mid = host_start + (host_end - host_start) / 2;
        return Some((2, sni_mid));
    }
    Some((2, (buf.len() / 3).max(16).min(buf.len() - 1)))
}

/// Splits a single TLS `ClientHello` record (`0x16 0x03 0x01 <len> <payload>`) into multiple
/// RFC-compliant TLS Handshake records at the given interior `payload_cuts`.
///
/// Every compliant TLS 1.2/1.3 server (CloudFront, Fastly, Cloudflare, Akamai) reassembles
/// handshake payloads across consecutive TLS records, whereas stateless/single-record ISP DPI
/// fails to extract the SNI hostname.
pub fn split_tls_client_hello_records(buf: &[u8], payload_cuts: &[usize]) -> Option<Vec<Vec<u8>>> {
    if buf.len() < 10 || buf[0] != 0x16 || buf[1] != 0x03 || buf[5] != 0x01 {
        return None;
    }
    let rec_len = u16::from_be_bytes([buf[3], buf[4]]) as usize;
    if 5 + rec_len > buf.len() || rec_len < 8 {
        return None;
    }

    let ver_major = buf[1];
    let ver_minor = buf[2];
    let payload = &buf[5..5 + rec_len];
    let trailing = &buf[5 + rec_len..];

    let mut cuts: Vec<usize> = payload_cuts
        .iter()
        .copied()
        .filter(|&c| c > 0 && c < payload.len())
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    if cuts.is_empty() {
        return None;
    }

    let mut records = Vec::with_capacity(cuts.len() + 2);
    let mut start = 0usize;
    for cut in cuts {
        let part = &payload[start..cut];
        let mut rec = Vec::with_capacity(5 + part.len());
        rec.push(0x16);
        rec.push(ver_major);
        rec.push(ver_minor);
        rec.extend_from_slice(&(part.len() as u16).to_be_bytes());
        rec.extend_from_slice(part);
        records.push(rec);
        start = cut;
    }
    if start < payload.len() {
        let part = &payload[start..];
        let mut rec = Vec::with_capacity(5 + part.len());
        rec.push(0x16);
        rec.push(ver_major);
        rec.push(ver_minor);
        rec.extend_from_slice(&(part.len() as u16).to_be_bytes());
        rec.extend_from_slice(part);
        records.push(rec);
    }
    if !trailing.is_empty() {
        records.push(trailing.to_vec());
    }
    Some(records)
}

fn jittered_delay(base: Duration, chunk_idx: usize, jitter: bool) -> Duration {
    if !jitter || base.is_zero() {
        return base;
    }
    // Lightweight deterministic micro-jitter (0..+4ms) to avoid fixed-interval DPI timing patterns
    // without adding noticeable handshake latency.
    const OFFSETS_MS: [u64; 6] = [0, 3, 1, 4, 2, 1];
    base + Duration::from_millis(OFFSETS_MS[chunk_idx % OFFSETS_MS.len()])
}

pub(crate) fn build_desync_chunks(
    buf: &[u8],
    strategy: DesyncStrategy,
) -> Option<(Vec<Vec<u8>>, Duration, bool)> {
    if buf.len() <= 8 || buf[0] != 0x16 || buf[1] != 0x03 {
        return None;
    }
    let sni_range = find_sni_range(buf);
    let (_, sni_mid) = find_sni_split_offsets(buf).unwrap_or((2, (buf.len() / 2).max(6)));
    let sni_rel = sni_mid.saturating_sub(5).max(4);

    match strategy {
        DesyncStrategy::Disabled => None,
        DesyncStrategy::Auto | DesyncStrategy::TlsRecordSplit => {
            let recs = split_tls_client_hello_records(buf, &[sni_rel])?;
            Some((recs, Duration::from_millis(14), false))
        }
        DesyncStrategy::TlsRecordMicro => {
            let recs = split_tls_client_hello_records(buf, &[1, 6, sni_rel])?;
            Some((recs, Duration::from_millis(8), false))
        }
        DesyncStrategy::TlsSniMultiRecord => {
            let mut cuts = vec![1usize];
            if let Some((host_start, host_end)) = sni_range {
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                let span = rel_end.saturating_sub(rel_start);
                cuts.push(rel_start);
                if span >= 4 {
                    cuts.push(rel_start + span / 3);
                    cuts.push(rel_start + (span * 2) / 3);
                } else if span >= 2 {
                    cuts.push(rel_start + span / 2);
                }
                cuts.push(rel_end);
            } else {
                cuts.push(6);
                cuts.push(sni_rel);
            }
            let recs = split_tls_client_hello_records(buf, &cuts)?;
            Some((recs, Duration::from_millis(5), true))
        }
        DesyncStrategy::TlsHeaderSplitSni => {
            // Hybrid RFC-compliant TLS record fragmentation across the SNI hostname
            // PLUS TCP 1-byte split on the first TLS record header (`0x16` | `0x03 0x01 len`).
            let mut cuts = vec![1usize];
            if let Some((host_start, host_end)) = sni_range {
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                cuts.push(rel_start);
                let mut pos = rel_start + 2;
                while pos < rel_end {
                    cuts.push(pos);
                    pos += 2;
                }
                cuts.push(rel_end);
            } else {
                cuts.push(6);
                cuts.push(sni_rel);
            }
            let recs = split_tls_client_hello_records(buf, &cuts)?;
            let mut chunks = Vec::with_capacity(recs.len() + 2);
            for (idx, rec) in recs.into_iter().enumerate() {
                if idx == 0 && rec.len() > 5 {
                    chunks.push(rec[..1].to_vec());
                    chunks.push(rec[1..5].to_vec());
                    chunks.push(rec[5..].to_vec());
                } else {
                    chunks.push(rec);
                }
            }
            Some((chunks, Duration::from_millis(4), true))
        }
        DesyncStrategy::TlsSni1ByteRecord => {
            // Cut every single byte of the SNI hostname into its own valid TLS Handshake record
            // so neither a TLS record nor a TCP segment contains even a 2-byte piece of the domain.
            let mut cuts = vec![1usize];
            if let Some((host_start, host_end)) = sni_range {
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                for pos in rel_start..=rel_end {
                    cuts.push(pos);
                }
            } else {
                cuts.push(6);
                cuts.push(sni_rel.saturating_sub(1).max(2));
                cuts.push(sni_rel);
                cuts.push(sni_rel + 1);
            }
            let recs = split_tls_client_hello_records(buf, &cuts)?;
            Some((recs, Duration::from_millis(2), true))
        }
        DesyncStrategy::TlsKeyShareSplit => {
            // Hybrid split across TLS header (`0x16`), SNI boundaries, and TLS 1.3 `key_share` (`0x0033`)
            // to disrupt DPI state machines that inspect both SNI and the tail of ClientHello.
            let mut cuts = vec![1usize];
            if let Some((host_start, host_end)) = sni_range {
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                let rel_mid = rel_start + (rel_end - rel_start) / 2;
                cuts.push(rel_start);
                cuts.push(rel_mid);
                cuts.push(rel_end);
            } else {
                cuts.push(6);
                cuts.push(sni_rel);
            }
            if let Some((ks_start, ks_end)) = find_key_share_range(buf) {
                let rel_ks_start = ks_start.saturating_sub(5).max(2);
                let rel_ks_end = ks_end.saturating_sub(5).max(rel_ks_start + 1);
                let rel_ks_mid = rel_ks_start + (rel_ks_end - rel_ks_start) / 2;
                cuts.push(rel_ks_start);
                cuts.push(rel_ks_mid);
            }
            let recs = split_tls_client_hello_records(buf, &cuts)?;
            let mut chunks = Vec::with_capacity(recs.len() + 2);
            for (idx, rec) in recs.into_iter().enumerate() {
                if idx == 0 && rec.len() > 5 {
                    chunks.push(rec[..1].to_vec());
                    chunks.push(rec[1..5].to_vec());
                    chunks.push(rec[5..].to_vec());
                } else {
                    chunks.push(rec);
                }
            }
            Some((chunks, Duration::from_millis(4), true))
        }
        DesyncStrategy::TlsMultiSplitSld => {
            // zapret2-inspired `1,midsld` + SNI boundaries + TLS 1.3 `key_share` hybrid split.
            let mut cuts = vec![1usize];
            if let Some((host_start, host_end)) = sni_range {
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                let mid_sld = find_midsld_offset(buf, host_start, host_end)
                    .saturating_sub(5)
                    .clamp(rel_start + 1, rel_end.saturating_sub(1).max(rel_start + 1));
                cuts.push(rel_start);
                cuts.push(mid_sld);
                cuts.push(rel_end);
            } else {
                cuts.push(6);
                cuts.push(sni_rel);
            }
            if let Some((ks_start, ks_end)) = find_key_share_range(buf) {
                let rel_ks = ks_start.saturating_sub(5).max(2);
                let rel_ks_mid = rel_ks + ks_end.saturating_sub(ks_start) / 2;
                cuts.push(rel_ks);
                cuts.push(rel_ks_mid);
            }
            let recs = split_tls_client_hello_records(buf, &cuts)?;
            let mut chunks = Vec::with_capacity(recs.len() + 2);
            for (idx, rec) in recs.into_iter().enumerate() {
                if idx == 0 && rec.len() > 5 {
                    chunks.push(rec[..1].to_vec());
                    chunks.push(rec[1..5].to_vec());
                    chunks.push(rec[5..].to_vec());
                } else {
                    chunks.push(rec);
                }
            }
            Some((chunks, Duration::from_millis(3), true))
        }
        DesyncStrategy::SplitSni => {
            let c1 = 2usize.min(buf.len() - 1);
            let c2 = sni_mid.clamp(c1 + 1, buf.len() - 1);
            Some((
                vec![buf[..c1].to_vec(), buf[c1..c2].to_vec(), buf[c2..].to_vec()],
                Duration::from_millis(20),
                false,
            ))
        }
        DesyncStrategy::Split1Byte => {
            let c1 = 1usize;
            let c2 = sni_mid.clamp(c1 + 1, buf.len() - 1);
            Some((
                vec![buf[..c1].to_vec(), buf[c1..c2].to_vec(), buf[c2..].to_vec()],
                Duration::from_millis(25),
                false,
            ))
        }
        DesyncStrategy::MicroChunks(chunk) => {
            let step = chunk.clamp(2, 6);
            if let Some((host_start, host_end)) = sni_range {
                // Combined TLS record split at SNI boundaries + targeted micro-chunks inside the SNI hostname
                // so neither a single TLS record nor a single TCP segment ever contains the full domain.
                let rel_start = host_start.saturating_sub(5).max(2);
                let rel_end = host_end.saturating_sub(5).max(rel_start + 1);
                let mut cuts = vec![2usize, rel_start];
                let mut pos = rel_start + step;
                while pos < rel_end {
                    cuts.push(pos);
                    pos += step;
                }
                cuts.push(rel_end);
                if let Some(recs) = split_tls_client_hello_records(buf, &cuts) {
                    return Some((recs, Duration::from_millis(4), true));
                }

                // Fallback: pure TCP fragmentation targeted around & across the SNI range.
                let mut out = Vec::new();
                let pre = host_start.min(buf.len());
                if pre > 2 {
                    out.push(buf[..2].to_vec());
                    out.push(buf[2..pre].to_vec());
                } else if pre > 0 {
                    out.push(buf[..pre].to_vec());
                }
                let mut p = pre;
                let end_sni = host_end.min(buf.len());
                while p < end_sni {
                    let next = (p + step).min(end_sni);
                    out.push(buf[p..next].to_vec());
                    p = next;
                }
                if end_sni < buf.len() {
                    out.push(buf[end_sni..].to_vec());
                }
                return Some((out, Duration::from_millis(5), true));
            }

            // Fallback when SNI extension is absent: split around sni_mid rather than only the first 8*step bytes.
            let mut out = Vec::new();
            let c1 = 2usize.min(buf.len() - 1);
            out.push(buf[..c1].to_vec());
            let mid_start = sni_mid.saturating_sub(step * 2).max(c1);
            if mid_start > c1 {
                out.push(buf[c1..mid_start].to_vec());
            }
            let mid_end = (sni_mid + step * 2).min(buf.len());
            let mut p = mid_start;
            while p < mid_end {
                let next = (p + step).min(mid_end);
                out.push(buf[p..next].to_vec());
                p = next;
            }
            if mid_end < buf.len() {
                out.push(buf[mid_end..].to_vec());
            }
            Some((out, Duration::from_millis(5), true))
        }
    }
}

enum SplitState {
    PendingFirstWrite,
    DrainingChunks {
        chunks: Vec<Vec<u8>>,
        chunk_idx: usize,
        offset: usize,
        delay: Duration,
        jitter: bool,
        sleep: Option<Pin<Box<Sleep>>>,
    },
    Passthrough,
}

/// User-space `TcpStream` wrapper that applies TLS Record Fragmentation and/or delayed
/// TCP SNI splitting with `TCP_NODELAY` (no WinDivert driver, no admin privileges).
pub struct DesyncTcpStream {
    inner: TcpStream,
    strategy: DesyncStrategy,
    delay_scale: u32,
    state: SplitState,
}

impl DesyncTcpStream {
    pub fn new(stream: TcpStream, strategy: DesyncStrategy) -> Self {
        Self::new_with_delay_scale(stream, strategy, 1)
    }

    pub fn new_with_delay_scale(stream: TcpStream, strategy: DesyncStrategy, delay_scale: u32) -> Self {
        let _ = stream.set_nodelay(true);
        let state = match strategy {
            DesyncStrategy::Disabled => SplitState::Passthrough,
            _ => SplitState::PendingFirstWrite,
        };
        Self {
            inner: stream,
            strategy,
            delay_scale: delay_scale.clamp(1, 4),
            state,
        }
    }

    pub fn into_inner(self) -> TcpStream {
        self.inner
    }

    fn poll_drain_chunks(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        loop {
            let (chunks, chunk_idx, offset, delay, jitter, sleep) = match &mut self.state {
                SplitState::DrainingChunks {
                    chunks,
                    chunk_idx,
                    offset,
                    delay,
                    jitter,
                    sleep,
                } => (chunks, chunk_idx, offset, *delay, *jitter, sleep),
                _ => return Poll::Ready(Ok(())),
            };

            if let Some(timer) = sleep.as_mut() {
                match timer.as_mut().poll(cx) {
                    Poll::Pending => return Poll::Pending,
                    Poll::Ready(()) => {
                        *sleep = None;
                    }
                }
            }

            if *chunk_idx >= chunks.len() {
                self.state = SplitState::Passthrough;
                return Poll::Ready(Ok(()));
            }

            let cur = &chunks[*chunk_idx];
            if *offset >= cur.len() {
                *chunk_idx += 1;
                *offset = 0;
                if *chunk_idx >= chunks.len() {
                    self.state = SplitState::Passthrough;
                    return Poll::Ready(Ok(()));
                }
                let pause = jittered_delay(delay, *chunk_idx, jitter);
                if !pause.is_zero() {
                    *sleep = Some(Box::pin(tokio::time::sleep(pause)));
                }
                continue;
            }

            let slice = &cur[*offset..];
            match Pin::new(&mut self.inner).poll_write(cx, slice) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(0)) => {
                    return Poll::Ready(Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "failed to write desync chunk",
                    )));
                }
                Poll::Ready(Ok(written)) => {
                    *offset += written;
                    if *offset >= cur.len() {
                        *chunk_idx += 1;
                        *offset = 0;
                        if *chunk_idx >= chunks.len() {
                            self.state = SplitState::Passthrough;
                            return Poll::Ready(Ok(()));
                        }
                        // Pause briefly between chunks so WinSock/NIC flushes separate TCP packets.
                        let pause = jittered_delay(delay, *chunk_idx, jitter);
                        if !pause.is_zero() {
                            *sleep = Some(Box::pin(tokio::time::sleep(pause)));
                        }
                    }
                }
            }
        }
    }
}

impl AsyncRead for DesyncTcpStream {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        // Обязательно дожимаем отложенные чанки ClientHello даже если caller (tokio-rustls) уже перешёл к чтению ServerHello!
        if matches!(self.state, SplitState::DrainingChunks { .. })
            && let Poll::Ready(Err(e)) = self.poll_drain_chunks(cx)
        {
            return Poll::Ready(Err(e));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for DesyncTcpStream {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.state {
            SplitState::Passthrough => Pin::new(&mut self.inner).poll_write(cx, buf),
            SplitState::DrainingChunks { .. } => match self.poll_drain_chunks(cx) {
                Poll::Pending => Poll::Pending,
                Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => Pin::new(&mut self.inner).poll_write(cx, buf),
            },
            SplitState::PendingFirstWrite => {
                if let Some((chunks, delay, jitter)) = build_desync_chunks(buf, self.strategy) {
                    let accepted = buf.len();
                    let scaled_delay = delay.saturating_mul(self.delay_scale);
                    self.state = SplitState::DrainingChunks {
                        chunks,
                        chunk_idx: 0,
                        offset: 0,
                        delay: scaled_delay,
                        jitter,
                        sleep: None,
                    };
                    match self.poll_drain_chunks(cx) {
                        Poll::Ready(Err(e)) => Poll::Ready(Err(e)),
                        Poll::Ready(Ok(())) | Poll::Pending => Poll::Ready(Ok(accepted)),
                    }
                } else {
                    self.state = SplitState::Passthrough;
                    Pin::new(&mut self.inner).poll_write(cx, buf)
                }
            }
        }
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if matches!(self.state, SplitState::DrainingChunks { .. }) {
            match self.poll_drain_chunks(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {}
            }
        }
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        if matches!(self.state, SplitState::DrainingChunks { .. }) {
            match self.poll_drain_chunks(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Ready(Ok(())) => {}
            }
        }
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    fn build_fake_client_hello(hostname: &str) -> Vec<u8> {
        let host_bytes = hostname.as_bytes();
        let sni_entry_len = 1 + 2 + host_bytes.len();
        let sni_ext_data_len = 2 + sni_entry_len;
        let extensions_len = 4 + sni_ext_data_len;

        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]); // TLS 1.2 legacy version
        body.extend_from_slice(&[0xAA; 32]); // random
        body.push(0); // session_id len
        body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]); // cipher suite
        body.extend_from_slice(&[0x01, 0x00]); // compression
        body.extend_from_slice(&(extensions_len as u16).to_be_bytes());
        body.extend_from_slice(&[0x00, 0x00]); // SNI ext
        body.extend_from_slice(&(sni_ext_data_len as u16).to_be_bytes());
        body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
        body.push(0x00); // host_name
        body.extend_from_slice(&(host_bytes.len() as u16).to_be_bytes());
        body.extend_from_slice(host_bytes);

        let hs_len = body.len();
        let mut hs = vec![
            0x01,
            ((hs_len >> 16) & 0xFF) as u8,
            ((hs_len >> 8) & 0xFF) as u8,
            (hs_len & 0xFF) as u8,
        ];
        hs.extend_from_slice(&body);

        let mut record = vec![0x16, 0x03, 0x01];
        record.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        record.extend_from_slice(&hs);
        record
    }

    #[test]
    fn locates_sni_midpoint_inside_soundcloud_hostname() {
        let domain = "cf-hls-media.sndcdn.com";
        let hello = build_fake_client_hello(domain);
        let (cut1, cut2) = find_sni_split_offsets(&hello).expect("SNI offsets must be found");
        assert_eq!(cut1, 2);
        let host_pos = hello
            .windows(domain.len())
            .position(|w| w == domain.as_bytes())
            .unwrap();
        assert!(cut2 > host_pos && cut2 < host_pos + domain.len());
    }

    #[test]
    fn tls_record_split_preserves_exact_handshake_payload() {
        let domain = "cf-hls-media.sndcdn.com";
        let hello = build_fake_client_hello(domain);
        let (_, sni_mid) = find_sni_split_offsets(&hello).unwrap();
        let recs = split_tls_client_hello_records(&hello, &[1, 6, sni_mid - 5]).unwrap();
        assert_eq!(recs.len(), 4);

        let mut reassembled = Vec::new();
        for rec in &recs {
            assert_eq!(rec[0], 0x16);
            assert_eq!(rec[1], 0x03);
            assert_eq!(rec[2], 0x01);
            let len = u16::from_be_bytes([rec[3], rec[4]]) as usize;
            assert_eq!(len, rec.len() - 5);
            reassembled.extend_from_slice(&rec[5..]);
            assert!(
                !rec.windows(domain.len()).any(|w| w == domain.as_bytes()),
                "SNI domain leaked intact in one record"
            );
        }
        assert_eq!(reassembled, &hello[5..]);
    }

    #[tokio::test]
    async fn desync_stream_preserves_exact_bytes_for_tcp_split() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = build_fake_client_hello("api-v2.soundcloud.com");
        let expected = payload.clone();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut received = vec![0u8; expected.len()];
            sock.read_exact(&mut received).await.unwrap();
            assert_eq!(received, expected);
        });

        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::SplitSni);
        desync.write_all(&payload).await.unwrap();
        desync.flush().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn desync_stream_emits_valid_split_tls_records() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = build_fake_client_hello("cf-hls-media.sndcdn.com");
        let expected_handshake = payload[5..].to_vec();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            sock.read_to_end(&mut raw).await.unwrap();
            let mut pos = 0;
            let mut hs = Vec::new();
            let mut count = 0;
            while pos + 5 <= raw.len() {
                assert_eq!(raw[pos], 0x16);
                let l = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
                hs.extend_from_slice(&raw[pos + 5..pos + 5 + l]);
                pos += 5 + l;
                count += 1;
            }
            assert!(count >= 2);
            assert_eq!(hs, expected_handshake);
        });

        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::TlsRecordSplit);
        desync.write_all(&payload).await.unwrap();
        desync.flush().await.unwrap();
        desync.shutdown().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn desync_stream_drains_chunks_during_read_without_flush() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = build_fake_client_hello("api-v2.soundcloud.com");
        let expected = payload.clone();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut received = vec![0u8; expected.len()];
            sock.read_exact(&mut received).await.unwrap();
            assert_eq!(received, expected);
            sock.write_all(b"OK").await.unwrap();
        });

        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::SplitSni);
        desync.write_all(&payload).await.unwrap();
        let mut reply = [0u8; 2];
        tokio::time::timeout(Duration::from_secs(2), desync.read_exact(&mut reply))
            .await
            .expect("poll_read must drain remaining ClientHello chunks")
            .unwrap();
        assert_eq!(&reply, b"OK");
        server.await.unwrap();
    }

    #[test]
    fn micro_chunks_targets_sni_and_never_leaks_domain() {
        let domain = "api-v2.soundcloud.com";
        let hello = build_fake_client_hello(domain);
        let (chunks, _, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::MicroChunks(4)).unwrap();
        assert!(jitter);
        assert!(chunks.len() >= 6, "expected multi-split across SNI, got {}", chunks.len());

        let mut reassembled = Vec::new();
        for rec in &chunks {
            assert_eq!(rec[0], 0x16);
            let len = u16::from_be_bytes([rec[3], rec[4]]) as usize;
            assert_eq!(len, rec.len() - 5);
            reassembled.extend_from_slice(&rec[5..]);
            assert!(
                !rec.windows(domain.len()).any(|w| w == domain.as_bytes()),
                "MicroChunks leaked full SNI domain in a single chunk"
            );
            assert!(
                !rec.windows(b"soundcloud".len()).any(|w| w == b"soundcloud"),
                "MicroChunks leaked 'soundcloud' substring in a single chunk"
            );
        }
        assert_eq!(reassembled, &hello[5..]);
    }

    #[tokio::test]
    async fn tls_sni_multi_record_splits_at_sni_boundaries_and_reassembles() {
        let domain = "cf-hls-media.sndcdn.com";
        let hello = build_fake_client_hello(domain);
        let (chunks, _, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::TlsSniMultiRecord).unwrap();
        assert!(jitter);
        assert!(chunks.len() >= 5);
        for rec in &chunks {
            assert!(
                !rec.windows(domain.len()).any(|w| w == domain.as_bytes()),
                "TlsSniMultiRecord leaked full domain"
            );
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_handshake = hello[5..].to_vec();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            sock.read_to_end(&mut raw).await.unwrap();
            let mut pos = 0;
            let mut hs = Vec::new();
            let mut count = 0;
            while pos + 5 <= raw.len() {
                assert_eq!(raw[pos], 0x16);
                let l = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
                hs.extend_from_slice(&raw[pos + 5..pos + 5 + l]);
                pos += 5 + l;
                count += 1;
            }
            assert!(count >= 5);
            assert_eq!(hs, expected_handshake);
        });

        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::TlsSniMultiRecord);
        desync.write_all(&hello).await.unwrap();
        desync.flush().await.unwrap();
        desync.shutdown().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn tls_header_split_sni_splits_header_and_reassembles_valid_tls() {
        let domain = "api-v2.soundcloud.com";
        let hello = build_fake_client_hello(domain);
        let (chunks, _, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::TlsHeaderSplitSni).unwrap();
        assert!(jitter);
        assert_eq!(chunks[0], vec![0x16]);
        assert_eq!(chunks[1].len(), 4);
        assert!(chunks.len() >= 10);
        for rec in &chunks {
            assert!(
                !rec.windows(b"soundcloud".len()).any(|w| w == b"soundcloud"),
                "TlsHeaderSplitSni leaked 'soundcloud' in a single chunk"
            );
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_handshake = hello[5..].to_vec();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            sock.read_to_end(&mut raw).await.unwrap();
            let mut pos = 0;
            let mut hs = Vec::new();
            let mut count = 0;
            while pos + 5 <= raw.len() {
                assert_eq!(raw[pos], 0x16);
                let l = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
                hs.extend_from_slice(&raw[pos + 5..pos + 5 + l]);
                pos += 5 + l;
                count += 1;
            }
            assert!(count >= 6);
            assert_eq!(hs, expected_handshake);
        });

        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::TlsHeaderSplitSni);
        desync.write_all(&hello).await.unwrap();
        desync.flush().await.unwrap();
        desync.shutdown().await.unwrap();
        server.await.unwrap();
    }

    fn build_fake_client_hello_with_key_share(hostname: &str) -> Vec<u8> {
        let host_bytes = hostname.as_bytes();
        let sni_entry_len = 1 + 2 + host_bytes.len();
        let sni_ext_data_len = 2 + sni_entry_len;
        let ks_pub = [0x42u8; 32];
        let ks_entry_len = 2 + 2 + ks_pub.len();
        let ks_ext_data_len = 2 + ks_entry_len;
        let extensions_len = (4 + sni_ext_data_len) + (4 + ks_ext_data_len);

        let mut body = Vec::new();
        body.extend_from_slice(&[0x03, 0x03]);
        body.extend_from_slice(&[0xAA; 32]);
        body.push(0);
        body.extend_from_slice(&[0x00, 0x02, 0x13, 0x01]);
        body.extend_from_slice(&[0x01, 0x00]);
        body.extend_from_slice(&(extensions_len as u16).to_be_bytes());
        body.extend_from_slice(&[0x00, 0x00]);
        body.extend_from_slice(&(sni_ext_data_len as u16).to_be_bytes());
        body.extend_from_slice(&(sni_entry_len as u16).to_be_bytes());
        body.push(0x00);
        body.extend_from_slice(&(host_bytes.len() as u16).to_be_bytes());
        body.extend_from_slice(host_bytes);
        body.extend_from_slice(&[0x00, 0x33]); // key_share
        body.extend_from_slice(&(ks_ext_data_len as u16).to_be_bytes());
        body.extend_from_slice(&(ks_entry_len as u16).to_be_bytes());
        body.extend_from_slice(&[0x00, 0x1d]); // x25519
        body.extend_from_slice(&(ks_pub.len() as u16).to_be_bytes());
        body.extend_from_slice(&ks_pub);

        let hs_len = body.len();
        let mut hs = vec![
            0x01,
            ((hs_len >> 16) & 0xFF) as u8,
            ((hs_len >> 8) & 0xFF) as u8,
            (hs_len & 0xFF) as u8,
        ];
        hs.extend_from_slice(&body);
        let mut record = vec![0x16, 0x03, 0x01];
        record.extend_from_slice(&(hs.len() as u16).to_be_bytes());
        record.extend_from_slice(&hs);
        record
    }

    #[tokio::test]
    async fn tls_sni_1byte_record_never_holds_two_domain_bytes_in_one_record() {
        let domain = "soundcloud.com";
        let hello = build_fake_client_hello(domain);
        let (chunks, _, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::TlsSni1ByteRecord).unwrap();
        assert!(jitter);
        assert!(chunks.len() > domain.len());
        let mut reassembled = Vec::new();
        for rec in &chunks {
            assert_eq!(rec[0], 0x16);
            let len = u16::from_be_bytes([rec[3], rec[4]]) as usize;
            assert_eq!(len, rec.len() - 5);
            reassembled.extend_from_slice(&rec[5..]);
            assert!(
                !rec.windows(2).any(|w| w == b"so" || w == b"ou" || w == b"nd" || w == b"co"),
                "TlsSni1ByteRecord leaked 2-byte SNI slice inside record of len {len}"
            );
        }
        assert_eq!(reassembled, &hello[5..]);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_hs = hello[5..].to_vec();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            sock.read_to_end(&mut raw).await.unwrap();
            let mut pos = 0;
            let mut hs = Vec::new();
            while pos + 5 <= raw.len() {
                assert_eq!(raw[pos], 0x16);
                let l = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
                hs.extend_from_slice(&raw[pos + 5..pos + 5 + l]);
                pos += 5 + l;
            }
            assert_eq!(hs, expected_hs);
        });
        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync = DesyncTcpStream::new(client_tcp, DesyncStrategy::TlsSni1ByteRecord);
        desync.write_all(&hello).await.unwrap();
        desync.flush().await.unwrap();
        desync.shutdown().await.unwrap();
        server.await.unwrap();
    }

    #[tokio::test]
    async fn tls_key_share_split_splits_header_sni_and_key_share_and_reassembles() {
        let domain = "api-v2.soundcloud.com";
        let hello = build_fake_client_hello_with_key_share(domain);
        let ks_range = find_key_share_range(&hello).expect("key_share extension must be located");
        assert!(ks_range.1 <= hello.len() && ks_range.1 > ks_range.0);

        let (chunks, _, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::TlsKeyShareSplit).unwrap();
        assert!(jitter);
        assert_eq!(chunks[0], vec![0x16]);
        assert_eq!(chunks[1].len(), 4);
        assert!(chunks.len() >= 8);
        for chunk in &chunks {
            assert!(
                !chunk.windows(domain.len()).any(|w| w == domain.as_bytes()),
                "TlsKeyShareSplit leaked full SNI domain"
            );
            assert!(
                !chunk.windows(32).any(|w| w == [0x42u8; 32]),
                "TlsKeyShareSplit leaked entire key_share payload intact"
            );
        }

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_hs = hello[5..].to_vec();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut raw = Vec::new();
            sock.read_to_end(&mut raw).await.unwrap();
            let mut pos = 0;
            let mut hs = Vec::new();
            let mut count = 0;
            while pos + 5 <= raw.len() {
                assert_eq!(raw[pos], 0x16);
                let l = u16::from_be_bytes([raw[pos + 3], raw[pos + 4]]) as usize;
                hs.extend_from_slice(&raw[pos + 5..pos + 5 + l]);
                pos += 5 + l;
                count += 1;
            }
            assert!(count >= 6);
            assert_eq!(hs, expected_hs);
        });
        let client_tcp = TcpStream::connect(addr).await.unwrap();
        let mut desync =
            DesyncTcpStream::new_with_delay_scale(client_tcp, DesyncStrategy::TlsKeyShareSplit, 1);
        desync.write_all(&hello).await.unwrap();
        desync.flush().await.unwrap();
        desync.shutdown().await.unwrap();
        server.await.unwrap();
    }

    #[test]
    fn finds_midsld_and_builds_multi_split_sld_chunks() {
        let hello = build_fake_client_hello("api-v2.soundcloud.com");
        let (hs, he) = find_sni_range(&hello).expect("sni range");
        let mid = find_midsld_offset(&hello, hs, he);
        let host = std::str::from_utf8(&hello[hs..he]).unwrap();
        let rel = mid - hs;
        assert_eq!(host, "api-v2.soundcloud.com");
        assert!(
            rel > 7 && rel < 17,
            "expected midsld inside 'soundcloud', got byte {rel} of {host}"
        );
        let (chunks, delay, jitter) =
            build_desync_chunks(&hello, DesyncStrategy::TlsMultiSplitSld).expect("chunks");
        assert!(chunks.len() >= 4);
        assert!(jitter);
        assert!(delay <= Duration::from_millis(10));
        assert_eq!(chunks[0], &[0x16]);
    }
}
