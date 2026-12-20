use std::future::Future;

use bytes::Bytes;

/// Inclusive byte ranges of the initialization segment and the segment index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IndexInfo {
    pub init: (u64, u64),
    pub index: (u64, u64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Probe {
    Done(IndexInfo),
    NeedBytes { offset: u64, len: u64 },
    Invalid(String),
}

const MAX_HEAD: u64 = 4 << 20;

fn be_u32(b: &[u8]) -> u64 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64
}

/// Walks the top-level boxes of a fragmented MP4: init = `ftyp`..`moov`, index = `sidx`.
/// `buf` holds the file bytes starting at `buf_offset` (0 for the head).
pub fn probe_mp4(buf: &[u8], buf_offset: u64) -> Probe {
    let len = buf.len() as u64;
    let mut pos: u64 = 0;
    let mut moov_end: Option<u64> = None;
    loop {
        let abs = buf_offset + pos;
        if abs > MAX_HEAD {
            return Probe::Invalid("kein sidx in den ersten 4 MiB".into());
        }
        if pos + 8 > len {
            return Probe::NeedBytes { offset: abs, len: 16 };
        }
        let p = pos as usize;
        let size32 = be_u32(&buf[p..p + 4]);
        let kind = &buf[p + 4..p + 8];
        let (size, hdr) = match size32 {
            0 => return Probe::Invalid("Box ohne Größe".into()),
            1 => {
                if pos + 16 > len {
                    return Probe::NeedBytes { offset: abs, len: 16 };
                }
                (u64::from_be_bytes(buf[p + 8..p + 16].try_into().expect("8 bytes")), 16)
            }
            n => (n, 8),
        };
        if size < hdr || !kind.iter().all(|c| c.is_ascii_graphic()) {
            return Probe::Invalid("ungültige MP4-Box".into());
        }
        match kind {
            b"moof" | b"mdat" => return Probe::Invalid("kein sidx vor den Mediendaten".into()),
            b"sidx" => {
                let Some(moov_end) = moov_end else {
                    return Probe::Invalid("sidx vor moov".into());
                };
                if pos + size > len {
                    return Probe::NeedBytes { offset: abs, len: size };
                }
                return Probe::Done(IndexInfo { init: (0, moov_end), index: (abs, abs + size - 1) });
            }
            _ => {}
        }
        if pos + size > len {
            return Probe::NeedBytes { offset: abs, len: size };
        }
        if kind == b"moov" {
            moov_end = Some(abs + size - 1);
        }
        pos += size;
    }
}

const EBML: u64 = 0x1A45_DFA3;
const SEGMENT: u64 = 0x1853_8067;
const SEEK_HEAD: u64 = 0x114D_9B74;
const SEEK: u64 = 0x4DBB;
const SEEK_ID: u64 = 0x53AB;
const SEEK_POSITION: u64 = 0x53AC;
const CUES: u64 = 0x1C53_BB6B;
const CLUSTER: u64 = 0x1F43_B675;

enum Vint {
    Ok { value: u64, len: usize, unknown: bool },
    Short,
    Bad,
}

fn read_vint(b: &[u8], keep_marker: bool) -> Vint {
    let Some(&first) = b.first() else { return Vint::Short };
    let len = first.leading_zeros() as usize + 1;
    if len > 8 {
        return Vint::Bad;
    }
    if b.len() < len {
        return Vint::Short;
    }
    let mut v: u64 = if keep_marker { first as u64 } else { (first as u64) & ((1u64 << (8 - len)) - 1) };
    for &x in &b[1..len] {
        v = (v << 8) | x as u64;
    }
    let unknown = !keep_marker && v == (1u64 << (7 * len)) - 1;
    Vint::Ok { value: v, len, unknown }
}

/// Element header at `b`: (id, header length, data size or None if unknown-size).
enum Header {
    Ok { id: u64, hdr: u64, size: Option<u64> },
    Short,
    Bad,
}

fn read_header(b: &[u8]) -> Header {
    let (id, il) = match read_vint(b, true) {
        Vint::Ok { value, len, .. } if len <= 4 => (value, len),
        Vint::Ok { .. } | Vint::Bad => return Header::Bad,
        Vint::Short => return Header::Short,
    };
    match read_vint(&b[il..], false) {
        Vint::Ok { value, len, unknown } => {
            Header::Ok { id, hdr: (il + len) as u64, size: (!unknown).then_some(value) }
        }
        Vint::Short => Header::Short,
        Vint::Bad => Header::Bad,
    }
}

fn read_uint(b: &[u8]) -> u64 {
    b.iter().fold(0u64, |acc, &x| (acc << 8) | x as u64)
}

/// Cues position (relative to the segment data start) listed in a SeekHead body.
fn seekhead_cues(body: &[u8]) -> Option<u64> {
    let mut pos = 0usize;
    while pos < body.len() {
        let Header::Ok { id, hdr, size: Some(size) } = read_header(&body[pos..]) else { return None };
        let start = pos + hdr as usize;
        let end = start.checked_add(size as usize)?.min(body.len());
        if id == SEEK {
            let seek = &body[start..end];
            let (mut sid, mut spos, mut p) = (None, None, 0usize);
            while p < seek.len() {
                let Header::Ok { id, hdr, size: Some(size) } = read_header(&seek[p..]) else { break };
                let s = p + hdr as usize;
                let e = (s + size as usize).min(seek.len());
                match id {
                    SEEK_ID => sid = Some(read_uint(&seek[s..e])),
                    SEEK_POSITION => spos = Some(read_uint(&seek[s..e])),
                    _ => {}
                }
                p = e;
            }
            if sid == Some(CUES) {
                return spos;
            }
        }
        pos = end;
    }
    None
}

/// Finds init and Cues ranges of a WebM DASH track.
/// `head` holds the file bytes from offset 0; `extra` optionally holds bytes starting at a later offset.
pub fn probe_webm(head: &[u8], extra: Option<(u64, &[u8])>) -> Probe {
    let len = head.len() as u64;
    let need = |offset: u64| Probe::NeedBytes { offset, len: 4096 };
    // EBML header
    let (ebml_end, seg_start) = match read_header(head) {
        Header::Ok { id: EBML, hdr, size: Some(size) } => {
            let ebml_end = hdr + size;
            match read_header(head.get(ebml_end as usize..).unwrap_or(&[])) {
                Header::Ok { id: SEGMENT, hdr, .. } => (ebml_end, ebml_end + hdr),
                Header::Short => return need(ebml_end),
                _ => return Probe::Invalid("kein WebM-Segment".into()),
            }
        }
        Header::Short => return need(0),
        _ => return Probe::Invalid("kein EBML-Header".into()),
    };
    let _ = ebml_end;
    let mut pos = seg_start;
    let mut cues_rel: Option<u64> = None;
    loop {
        if pos > MAX_HEAD {
            return Probe::Invalid("keine Cues gefunden".into());
        }
        let (id, hdr, size) = match read_header(head.get(pos as usize..).unwrap_or(&[])) {
            Header::Ok { id, hdr, size } => (id, hdr, size),
            Header::Short => return need(pos),
            Header::Bad => return Probe::Invalid("ungültiges WebM-Element".into()),
        };
        match id {
            CUES => {
                let Some(size) = size else { return Probe::Invalid("Cues ohne Größe".into()) };
                return Probe::Done(IndexInfo { init: (0, pos - 1), index: (pos, pos + hdr + size - 1) });
            }
            CLUSTER => {
                let Some(rel) = cues_rel else { return Probe::Invalid("keine Cues im SeekHead".into()) };
                let cues_at = seg_start + rel;
                return match extra {
                    Some((off, bytes)) if off == cues_at => match read_header(bytes) {
                        Header::Ok { id: CUES, hdr, size: Some(size) } => {
                            Probe::Done(IndexInfo { init: (0, pos - 1), index: (cues_at, cues_at + hdr + size - 1) })
                        }
                        Header::Short => need(cues_at),
                        _ => Probe::Invalid("Cues-Verweis zeigt ins Leere".into()),
                    },
                    _ => need(cues_at),
                };
            }
            _ => {}
        }
        let Some(size) = size else { return Probe::Invalid("Element ohne Größe vor den Cues".into()) };
        let end = pos + hdr + size;
        if id == SEEK_HEAD {
            if end > len {
                return Probe::NeedBytes { offset: pos, len: hdr + size };
            }
            cues_rel = seekhead_cues(&head[(pos + hdr) as usize..end as usize]);
        }
        pos = end;
    }
}

/// Fetches as many bytes as the parser asks for (at most 6 rounds) and returns the index info.
pub async fn probe_with<F, Fut>(is_webm: bool, mut fetch: F) -> anyhow::Result<IndexInfo>
where
    F: FnMut(u64, u64) -> Fut,
    Fut: Future<Output = anyhow::Result<Bytes>>,
{
    let mut head: Vec<u8> = fetch(0, 4096).await?.to_vec();
    let mut extra: Option<(u64, Vec<u8>)> = None;
    for _ in 0..6 {
        let r = if is_webm {
            probe_webm(&head, extra.as_ref().map(|(o, b)| (*o, b.as_slice())))
        } else {
            probe_mp4(&head, 0)
        };
        match r {
            Probe::Done(i) => return Ok(i),
            Probe::Invalid(e) => anyhow::bail!(e),
            Probe::NeedBytes { offset, len } => {
                let head_end = head.len() as u64;
                if offset <= head_end {
                    let want = (offset + len).saturating_sub(head_end).max(4096);
                    let more = fetch(head_end, want).await?;
                    if more.is_empty() {
                        anyhow::bail!("Datei endet vor dem Index");
                    }
                    head.extend_from_slice(&more);
                } else {
                    let prev = extra.as_ref().map(|(o, b)| (*o, b.len()));
                    let want = match prev {
                        Some((o, l)) if o == offset => (l as u64 * 2).max(len),
                        _ => len,
                    };
                    let bytes = fetch(offset, want).await?;
                    if bytes.is_empty() {
                        anyhow::bail!("Index liegt hinter dem Dateiende");
                    }
                    extra = Some((offset, bytes.to_vec()));
                }
            }
        }
    }
    anyhow::bail!("Index nicht gefunden")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(name: &str) -> Vec<u8> {
        std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
    }

    fn done(init: (u64, u64), index: (u64, u64)) -> Probe {
        Probe::Done(IndexInfo { init, index })
    }

    #[test]
    fn mp4_av1() {
        assert_eq!(probe_mp4(&fx("mp4_av1_395_head.bin"), 0), done((0, 699), (700, 767)));
    }

    #[test]
    fn mp4_aac() {
        assert_eq!(probe_mp4(&fx("m4a_aac_140_head.bin"), 0), done((0, 722), (723, 778)));
    }

    #[test]
    fn webm_vp9() {
        assert_eq!(probe_webm(&fx("webm_vp9_278_head.bin"), None), done((0, 216), (217, 265)));
    }

    #[test]
    fn webm_opus() {
        assert_eq!(probe_webm(&fx("webm_opus_251_head.bin"), None), done((0, 258), (259, 292)));
    }

    #[test]
    fn mp4_truncated() {
        let head = fx("mp4_av1_395_head.bin");
        match probe_mp4(&head[..720], 0) {
            Probe::NeedBytes { offset, .. } => assert_eq!(offset, 700),
            other => panic!("{other:?}"),
        }
        match probe_mp4(&head[..20], 0) {
            Probe::NeedBytes { offset, .. } => assert_eq!(offset, 0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn garbage() {
        assert!(matches!(probe_mp4(&[0u8; 4096], 0), Probe::Invalid(_)));
        assert!(matches!(probe_webm(&[0u8; 4096], None), Probe::Invalid(_)));
        // mp4 without sidx before moof
        let mut b = Vec::new();
        for (t, size) in [(b"ftyp", 16u32), (b"moov", 16), (b"moof", 16)] {
            b.extend_from_slice(&size.to_be_bytes());
            b.extend_from_slice(t);
            b.extend_from_slice(&[0u8; 8]);
        }
        assert!(matches!(probe_mp4(&b, 0), Probe::Invalid(_)));
    }

    fn el(id: &[u8], body: &[u8]) -> Vec<u8> {
        // size as 8-byte vint
        let mut v = id.to_vec();
        let n = body.len() as u64;
        v.push(0x01);
        v.extend_from_slice(&n.to_be_bytes()[1..]);
        v.extend_from_slice(body);
        v
    }

    /// EBML + Segment(unknown body size given) with SeekHead -> Cues at `cues_rel`, Info, Tracks, Cluster.
    fn synthetic_webm(cues_rel: u64) -> (Vec<u8>, u64, u64) {
        let ebml = el(&[0x1A, 0x45, 0xDF, 0xA3], &[0x42, 0x86, 0x81, 0x01]);
        let seek = el(&[0x4D, 0xBB], &[el(&[0x53, 0xAB], &[0x1C, 0x53, 0xBB, 0x6B]), el(&[0x53, 0xAC], &cues_rel.to_be_bytes())].concat());
        let seekhead = el(&[0x11, 0x4D, 0x9B, 0x74], &seek);
        let info = el(&[0x15, 0x49, 0xA9, 0x66], &[0u8; 10]);
        let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &[0u8; 20]);
        let cluster = el(&[0x1F, 0x43, 0xB6, 0x75], &[0u8; 30]);
        let body = [seekhead, info, tracks, cluster].concat();
        let mut file = ebml.clone();
        file.extend_from_slice(&[0x18, 0x53, 0x80, 0x67, 0x01, 0, 0, 0, 0, 0, 0x20, 0]); // segment size 8192
        let seg_start = file.len() as u64;
        let first_cluster = seg_start + body.len() as u64 - (4 + 8 + 30);
        file.extend_from_slice(&body);
        (file, seg_start, first_cluster)
    }

    #[test]
    fn webm_cues_at_end() {
        let (head, s, first_cluster) = synthetic_webm(5000);
        match probe_webm(&head, None) {
            Probe::NeedBytes { offset, .. } => assert_eq!(offset, s + 5000),
            other => panic!("{other:?}"),
        }
        let cues = el(&[0x1C, 0x53, 0xBB, 0x6B], &[0u8; 20]);
        let r = probe_webm(&head, Some((s + 5000, &cues)));
        assert_eq!(r, done((0, first_cluster - 1), (s + 5000, s + 5000 + cues.len() as u64 - 1)));
    }

    #[tokio::test]
    async fn probe_with_fetches_more() {
        let head = fx("mp4_av1_395_head.bin");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r = probe_with(false, |off, len| {
            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let end = ((off + len.min(720)) as usize).min(head.len());
            let b = Bytes::copy_from_slice(&head[off as usize..end]);
            async move { Ok(b) }
        })
        .await
        .unwrap();
        assert_eq!(r, IndexInfo { init: (0, 699), index: (700, 767) });
        assert!(calls.load(std::sync::atomic::Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn probe_with_webm_cues_at_end() {
        let (mut file, s, first_cluster) = synthetic_webm(5000);
        file.resize((s + 5000) as usize, 0);
        let cues = el(&[0x1C, 0x53, 0xBB, 0x6B], &[0u8; 20]);
        file.extend_from_slice(&cues);
        let r = probe_with(true, |off, len| {
            let end = ((off + len) as usize).min(file.len());
            let b = Bytes::copy_from_slice(&file[off as usize..end]);
            async move { Ok(b) }
        })
        .await
        .unwrap();
        assert_eq!(r, IndexInfo { init: (0, first_cluster - 1), index: (s + 5000, s + 5000 + cues.len() as u64 - 1) });
    }
}
