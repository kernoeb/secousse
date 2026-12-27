//! One shape for both formats Twitch serves live: fMP4 (some channels) and
//! MPEG-TS (others). Video is H.264 with 4-byte NAL lengths; audio is AAC.

use crate::mp4;

#[derive(Clone, Debug, PartialEq)]
pub struct VideoFormat {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AudioFormat {
    pub sample_rate: u32,
    pub channels: u16,
    /// The `esds` payload (an `ES_Descriptor`), `CoreAudio`'s AAC magic cookie.
    pub cookie: Vec<u8>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub video: bool,
    /// Seconds on the segment's own clock.
    pub pts: f64,
    pub dts: f64,
    pub duration: f64,
    pub sync: bool,
    pub data: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Segment {
    pub video: Option<VideoFormat>,
    pub audio: Option<AudioFormat>,
    pub frames: Vec<Frame>,
}

/// fMP4 needs its init segment; MPEG-TS carries everything itself.
pub fn demux(bytes: &[u8], init: Option<&[u8]>) -> Segment {
    if bytes.first() == Some(&0x47) {
        ts(bytes)
    } else {
        fmp4(bytes, init.unwrap_or_default())
    }
}

fn fmp4(bytes: &[u8], init: &[u8]) -> Segment {
    let tracks = mp4::parse_init(init);
    let mut seg = Segment::default();
    for t in &tracks {
        if t.video && &t.config_box == b"avcC" {
            seg.video = avcc_params(&t.config);
        } else if !t.video && &t.config_box == b"esds" {
            seg.audio = Some(AudioFormat { sample_rate: t.sample_rate, channels: t.channels, cookie: t.config.clone() });
        }
    }
    for s in mp4::parse_fragments(bytes, &tracks) {
        let Some(t) = tracks.iter().find(|t| t.id == s.track) else { continue };
        let ts = f64::from(t.timescale.max(1));
        seg.frames.push(Frame {
            video: t.video,
            pts: (s.dts + s.cto) as f64 / ts,
            dts: s.dts as f64 / ts,
            duration: f64::from(s.duration) / ts,
            sync: s.sync,
            data: match s.offset.checked_add(s.size).and_then(|end| bytes.get(s.offset..end)) {
                Some(d) => d.to_vec(),
                // A sample outside the data (a cut or corrupt segment): skip it.
                None => continue,
            },
        });
    }
    seg
}

/// fMP4 read as it downloads: each complete `moof` + `mdat` fragment is
/// demuxed at once (Twitch puts about 19 in a 2 s segment).
pub struct Fmp4Stream {
    buf: Vec<u8>,
    tracks: Vec<mp4::Track>,
    pub seg: Segment,
}

impl Fmp4Stream {
    pub fn new(init: &[u8]) -> Self {
        let mut seg = Segment::default();
        let tracks = mp4::parse_init(init);
        for t in &tracks {
            if t.video && &t.config_box == b"avcC" {
                seg.video = avcc_params(&t.config);
            } else if !t.video && &t.config_box == b"esds" {
                seg.audio = Some(AudioFormat { sample_rate: t.sample_rate, channels: t.channels, cookie: t.config.clone() });
            }
        }
        Self { buf: Vec::new(), tracks, seg }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
        // Whole top-level boxes only; a fragment is a moof and the mdat after it.
        let mut used = 0;
        let mut moof: Option<usize> = None;
        for (kind, start, _, end) in mp4::boxes(&self.buf) {
            match &kind {
                b"moof" => moof = Some(start),
                b"mdat" => {
                    if let Some(fragment) = moof.take().and_then(|m| self.buf.get(m..end)) {
                        let frames = fmp4_frames(fragment, &self.tracks);
                        self.seg.frames.extend(frames);
                    }
                    used = end;
                }
                _ => {
                    if moof.is_none() {
                        used = end;
                    }
                }
            }
        }
        self.buf.drain(..used);
    }

    pub fn take(&mut self) -> Vec<Frame> {
        std::mem::take(&mut self.seg.frames)
    }
}

fn fmp4_frames(bytes: &[u8], tracks: &[mp4::Track]) -> Vec<Frame> {
    let mut out = Vec::new();
    for s in mp4::parse_fragments(bytes, tracks) {
        let Some(t) = tracks.iter().find(|t| t.id == s.track) else { continue };
        let ts = f64::from(t.timescale.max(1));
        out.push(Frame {
            video: t.video,
            pts: (s.dts + s.cto) as f64 / ts,
            dts: s.dts as f64 / ts,
            duration: f64::from(s.duration) / ts,
            sync: s.sync,
            data: match s.offset.checked_add(s.size).and_then(|end| bytes.get(s.offset..end)) {
                Some(d) => d.to_vec(),
                // A sample outside the data (a cut or corrupt segment): skip it.
                None => continue,
            },
        });
    }
    out
}

/// SPS and PPS out of an `avcC` box.
fn avcc_params(c: &[u8]) -> Option<VideoFormat> {
    let mut at = 5;
    let n_sps = usize::from(*c.get(at)? & 0x1f);
    at += 1;
    let mut sps = None;
    for _ in 0..n_sps {
        let len = usize::from(u16::from_be_bytes(c.get(at..at + 2)?.try_into().ok()?));
        let set = c.get(at + 2..at + 2 + len)?;
        sps.get_or_insert_with(|| set.to_vec());
        at += 2 + len;
    }
    let n_pps = usize::from(*c.get(at)?);
    at += 1;
    let mut pps = None;
    for _ in 0..n_pps {
        let len = usize::from(u16::from_be_bytes(c.get(at..at + 2)?.try_into().ok()?));
        let set = c.get(at + 2..at + 2 + len)?;
        pps.get_or_insert_with(|| set.to_vec());
        at += 2 + len;
    }
    Some(VideoFormat { sps: sps?, pps: pps? })
}

/// MPEG-TS, whole segment at once.
fn ts(bytes: &[u8]) -> Segment {
    let mut stream = TsStream::default();
    stream.push(bytes);
    stream.finish();
    stream.seg
}

/// MPEG-TS read as it downloads: PAT → PMT → H.264 and AAC. Frames come out
/// in decode order as soon as they are complete, about 2 frames behind.
#[derive(Default)]
pub struct TsStream {
    rest: Vec<u8>,
    pmt_pid: Option<u16>,
    video_pid: Option<u16>,
    audio_pid: Option<u16>,
    pes: std::collections::HashMap<u16, Vec<u8>>,
    /// The video frame being assembled: (pts, dts, Annex B bytes).
    pending: Option<(f64, f64, Vec<u8>)>,
    last_duration: f64,
    audio_time: Option<f64>,
    /// Formats seen so far, and the frames not taken yet.
    pub seg: Segment,
}

impl TsStream {
    pub fn push(&mut self, bytes: &[u8]) {
        self.rest.extend_from_slice(bytes);
        let whole = self.rest.len() / 188 * 188;
        let packets: Vec<u8> = self.rest.drain(..whole).collect();
        for p in packets.as_chunks::<188>().0 {
            self.packet(p);
        }
    }

    /// The segment ended: the last PES packets and frame are complete.
    pub fn finish(&mut self) {
        let mut left: Vec<(u16, Vec<u8>)> = self.pes.drain().collect();
        left.sort_by_key(|(pid, _)| Some(*pid) != self.video_pid);
        for (pid, data) in left {
            self.pes_done(pid, &data);
        }
        self.finish_frame(None);
    }

    /// Frames ready, in decode order.
    pub fn take(&mut self) -> Vec<Frame> {
        std::mem::take(&mut self.seg.frames)
    }

    // Bounds come from the packet and length checks around each access; the
    // fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
    #[allow(clippy::indexing_slicing)]
    fn packet(&mut self, p: &[u8]) {
        if p[0] != 0x47 {
            return;
        }
        let start = p[1] & 0x40 != 0;
        let pid = (u16::from(p[1] & 0x1f) << 8) | u16::from(p[2]);
        let afc = (p[3] >> 4) & 0x3;
        let mut at = 4;
        if afc & 0x2 != 0 {
            at += 1 + usize::from(p[4]);
        }
        if afc & 0x1 == 0 || at >= 188 {
            return;
        }
        let payload = &p[at..];
        if pid == 0 || Some(pid) == self.pmt_pid {
            if start {
                self.table(pid, payload);
            }
            return;
        }
        if Some(pid) != self.video_pid && Some(pid) != self.audio_pid {
            return;
        }
        if start && let Some(prev) = self.pes.remove(&pid) {
            self.pes_done(pid, &prev);
        }
        if start || self.pes.contains_key(&pid) {
            self.pes.entry(pid).or_default().extend_from_slice(payload);
        }
    }

    // Bounds come from the packet and length checks around each access; the
    // fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
    #[allow(clippy::indexing_slicing)]
    fn table(&mut self, pid: u16, payload: &[u8]) {
        let Some(table) = payload.get(1 + usize::from(payload[0])..) else { return };
        if table.len() < 12 {
            return;
        }
        let section_len = (usize::from(table[1] & 0x0f) << 8) | usize::from(table[2]);
        let end = (3 + section_len).min(table.len()).saturating_sub(4);
        if pid == 0 {
            // PAT: the first program's PMT.
            let mut i = 8;
            while i + 4 <= end {
                let program = u16::from_be_bytes([table[i], table[i + 1]]);
                if program != 0 {
                    self.pmt_pid = Some((u16::from(table[i + 2] & 0x1f) << 8) | u16::from(table[i + 3]));
                    break;
                }
                i += 4;
            }
        } else {
            let info_len = (usize::from(table[10] & 0x0f) << 8) | usize::from(table[11]);
            let mut i = 12 + info_len;
            while i + 5 <= end {
                let kind = table[i];
                let es = (u16::from(table[i + 1] & 0x1f) << 8) | u16::from(table[i + 2]);
                let es_info = (usize::from(table[i + 3] & 0x0f) << 8) | usize::from(table[i + 4]);
                match kind {
                    0x1b => self.video_pid = self.video_pid.or(Some(es)),
                    0x0f => self.audio_pid = self.audio_pid.or(Some(es)),
                    _ => {}
                }
                i += 5 + es_info;
            }
        }
    }

    // Bounds come from the packet and length checks around each access; the
    // fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
    #[allow(clippy::indexing_slicing)]
    fn pes_done(&mut self, pid: u16, data: &[u8]) {
        let Some((stamps, body)) = pes_header(data) else { return };
        if Some(pid) == self.video_pid {
            match stamps {
                Some((pts, dts)) => {
                    // Twitch cuts PES packets mid-frame: the bytes before this
                    // packet's first start code end the previous frame.
                    let cut = start_code(body).unwrap_or(body.len());
                    if let Some((_, _, b)) = self.pending.as_mut() {
                        b.extend_from_slice(&body[..cut]);
                    }
                    self.finish_frame(Some(dts));
                    self.pending = Some((pts, dts, body[cut..].to_vec()));
                }
                // No timestamp: the rest of the current frame.
                None => {
                    if let Some((_, _, b)) = self.pending.as_mut() {
                        b.extend_from_slice(body);
                    }
                }
            }
        } else if let Some(t) = stamps.map(|(pts, _)| pts).or(self.audio_time) {
            self.audio_time = Some(adts_frames(body, t, &mut self.seg));
        }
    }

    /// The pending frame is complete; it lasts until `next_dts`.
    fn finish_frame(&mut self, next_dts: Option<f64>) {
        let Some((pts, dts, body)) = self.pending.take() else { return };
        let duration = next_dts.map(|n| n - dts).filter(|d| *d > 0.0).unwrap_or(if self.last_duration > 0.0 { self.last_duration } else { 1.0 / 60.0 });
        self.last_duration = duration;
        let mut seg = std::mem::take(&mut self.seg);
        if let Some(mut f) = h264_frame(&body, pts, dts, &mut seg) {
            f.duration = duration;
            seg.frames.push(f);
        }
        self.seg = seg;
    }
}

/// Where the first `00 00 01` (or `00 00 00 01`) start code begins.
// Bounds come from the packet and length checks around each access; the
// fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
#[allow(clippy::indexing_slicing)]
fn start_code(b: &[u8]) -> Option<usize> {
    let i = b.windows(3).position(|w| w == [0, 0, 1])?;
    Some(if i > 0 && b[i - 1] == 0 { i - 1 } else { i })
}

/// (pts, dts) in seconds when present, and the PES payload.
// Bounds come from the packet and length checks around each access; the
// fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
#[allow(clippy::indexing_slicing)]
fn pes_header(d: &[u8]) -> Option<(Option<(f64, f64)>, &[u8])> {
    if d.get(0..3)? != [0, 0, 1] {
        return None;
    }
    let flags = *d.get(7)?;
    let header_len = usize::from(*d.get(8)?);
    let stamp = |i: usize| -> Option<f64> {
        let b = d.get(i..i + 5)?;
        let v = (u64::from(b[0] & 0x0e) << 29)
            | (u64::from(b[1]) << 22)
            | (u64::from(b[2] & 0xfe) << 14)
            | (u64::from(b[3]) << 7)
            | (u64::from(b[4]) >> 1);
        Some(v as f64 / 90_000.0)
    };
    let body = d.get(9 + header_len..)?;
    if flags & 0x80 == 0 {
        return Some((None, body));
    }
    let pts = stamp(9)?;
    let dts = if flags & 0x40 != 0 { stamp(14)? } else { pts };
    Some((Some((pts, dts)), body))
}

/// An Annex B access unit → 4-byte length-prefixed NAL units.
// Bounds come from the packet and length checks around each access; the
// fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
#[allow(clippy::indexing_slicing)]
fn h264_frame(body: &[u8], pts: f64, dts: f64, seg: &mut Segment) -> Option<Frame> {
    let mut nals = Vec::new();
    let mut i = 0;
    let mut start = None;
    while i + 3 <= body.len() {
        if body[i] == 0 && body[i + 1] == 0 && body[i + 2] == 1 {
            if let Some(s) = start {
                let mut end = i;
                while end > s && body[end - 1] == 0 {
                    end -= 1;
                }
                nals.push(&body[s..end]);
            }
            i += 3;
            start = Some(i);
        } else {
            i += 1;
        }
    }
    if let Some(s) = start {
        nals.push(&body[s..]);
    }
    let mut data = Vec::with_capacity(body.len() + 16);
    let mut sync = false;
    let (mut sps, mut pps) = (None, None);
    for nal in nals {
        let Some(&header) = nal.first() else { continue };
        match header & 0x1f {
            9 => continue,
            7 => sps = Some(nal.to_vec()),
            8 => pps = Some(nal.to_vec()),
            5 => sync = true,
            _ => {}
        }
        // A NAL unit over 4 GB is not H.264 we can carry: drop it.
        let Ok(len) = u32::try_from(nal.len()) else { continue };
        data.extend_from_slice(&len.to_be_bytes());
        data.extend_from_slice(nal);
    }
    if let (Some(sps), Some(pps)) = (sps, pps) {
        seg.video.get_or_insert(VideoFormat { sps, pps });
    }
    (!data.is_empty()).then_some(Frame { video: true, pts, dts, duration: 0.0, sync, data })
}

const RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

/// ADTS frames → raw AAC frames, and the format from the first header.
/// Returns where the next frame would start.
// Bounds come from the packet and length checks around each access; the
// fuzz test (`malformed_input_never_panics`) feeds it corrupt TS.
#[allow(clippy::indexing_slicing)]
fn adts_frames(body: &[u8], pts: f64, seg: &mut Segment) -> f64 {
    let mut at = 0;
    let mut t = pts;
    while at + 7 <= body.len() {
        let h = &body[at..];
        if h[0] != 0xff || h[1] & 0xf0 != 0xf0 {
            break;
        }
        let crc = h[1] & 0x01 == 0;
        let profile = (h[2] >> 6) + 1;
        let rate_index = (h[2] >> 2) & 0x0f;
        let channels = ((h[2] & 0x01) << 2) | (h[3] >> 6);
        let len = (usize::from(h[3] & 0x03) << 11) | (usize::from(h[4]) << 3) | (usize::from(h[5]) >> 5);
        let header = if crc { 9 } else { 7 };
        if len < header || at + len > body.len() {
            break;
        }
        let rate = RATES.get(usize::from(rate_index)).copied().unwrap_or(48000);
        if seg.audio.is_none() {
            let asc = [(profile << 3) | (rate_index >> 1), ((rate_index & 1) << 7) | (channels << 3)];
            seg.audio = Some(AudioFormat { sample_rate: rate, channels: u16::from(channels), cookie: esds_payload(&asc) });
        }
        let duration = 1024.0 / f64::from(rate);
        seg.frames.push(Frame {
            video: false,
            pts: t,
            dts: t,
            duration,
            sync: true,
            data: body[at + header..at + len].to_vec(),
        });
        t += duration;
        at += len;
    }
    t
}

/// An `ES_Descriptor` around an `AudioSpecificConfig`, as an `esds` box holds it.
/// Its lengths are single bytes: our config is 2 bytes, far below 128.
#[allow(clippy::cast_possible_truncation)]
fn esds_payload(asc: &[u8]) -> Vec<u8> {
    let dsi = [&[0x05, asc.len() as u8][..], asc].concat();
    let dcd_body = [&[0x40, 0x15, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0][..], &dsi].concat();
    let dcd = [&[0x04, dcd_body.len() as u8][..], &dcd_body].concat();
    let es_body = [&[0, 2, 0][..], &dcd, &[0x06, 0x01, 0x02]].concat();
    [&[0x03, es_body.len() as u8][..], &es_body].concat()
}

#[cfg(test)]
mod tests {
    /// `SECOUSSE_TEST_TS` is a real Twitch MPEG-TS segment.
    #[test]
    fn demuxes_a_twitch_ts_segment() {
        let Ok(path) = std::env::var("SECOUSSE_TEST_TS") else { return };
        let bytes = std::fs::read(path).unwrap();
        let seg = super::demux(&bytes, None);
        let video: Vec<_> = seg.frames.iter().filter(|f| f.video).collect();
        let audio: Vec<_> = seg.frames.iter().filter(|f| !f.video).collect();
        println!(
            "video {} frames ({} sync), {:.3}-{:.3} s; audio {} frames, {:.3}-{:.3} s; sps {} pps {}; audio {:?}",
            video.len(),
            video.iter().filter(|f| f.sync).count(),
            video.first().map_or(0.0, |f| f.dts),
            video.last().map_or(0.0, |f| f.dts + f.duration),
            audio.len(),
            audio.first().map_or(0.0, |f| f.pts),
            audio.last().map_or(0.0, |f| f.pts + f.duration),
            seg.video.as_ref().map_or(0, |v| v.sps.len()),
            seg.video.as_ref().map_or(0, |v| v.pps.len()),
            seg.audio.as_ref().map(|a| (a.sample_rate, a.channels)),
        );
        assert!(video.len() > 30 && !audio.is_empty() && seg.video.is_some() && seg.audio.is_some());
    }
}

#[cfg(test)]
mod dump {
    /// `SECOUSSE_TEST_TS` → `SECOUSSE_TEST_OUT` as Annex B H.264, for ffmpeg to check.
    #[test]
    fn dump_annex_b() {
        let (Ok(path), Ok(out)) = (std::env::var("SECOUSSE_TEST_TS"), std::env::var("SECOUSSE_TEST_OUT")) else { return };
        let init = std::env::var("SECOUSSE_TEST_INIT").ok().map(|i| std::fs::read(i).unwrap());
        let seg = super::demux(&std::fs::read(path).unwrap(), init.as_deref());
        let mut h264 = Vec::new();
        for f in seg.frames.iter().filter(|f| f.video) {
            let mut at = 0;
            while at + 4 <= f.data.len() {
                let len = u32::from_be_bytes(f.data[at..at + 4].try_into().unwrap()) as usize;
                h264.extend_from_slice(&[0, 0, 0, 1]);
                h264.extend_from_slice(&f.data[at + 4..at + 4 + len]);
                at += 4 + len;
            }
        }
        std::fs::write(out, h264).unwrap();
    }
}

#[cfg(test)]
mod fmp4_stream {
    /// `SECOUSSE_TEST_INIT` + `SECOUSSE_TEST_FMP4`: fed in 7 KB chunks, the same
    /// frames as the segment demuxed whole.
    #[test]
    fn chunked_equals_whole() {
        let (Ok(init), Ok(seg)) = (std::env::var("SECOUSSE_TEST_INIT"), std::env::var("SECOUSSE_TEST_FMP4")) else { return };
        let (init, seg) = (std::fs::read(init).unwrap(), std::fs::read(seg).unwrap());
        let whole = super::demux(&seg, Some(&init)).frames;
        let mut stream = super::Fmp4Stream::new(&init);
        let mut chunked = Vec::new();
        for c in seg.chunks(7000) {
            stream.push(c);
            chunked.extend(stream.take());
        }
        assert_eq!(whole.len(), chunked.len());
        assert!(whole.iter().zip(&chunked).all(|(a, b)| a.data == b.data && a.dts == b.dts && a.video == b.video));
        println!("{} frames identical", whole.len());
    }
}

#[cfg(test)]
mod fuzz {
    /// `SECOUSSE_FUZZ_DIR` holds `ts.ts`, `init.mp4` and `seg.m4s` from Twitch.
    /// Truncated and corrupted copies must never panic.
    #[test]
    fn malformed_input_never_panics() {
        let Ok(dir) = std::env::var("SECOUSSE_FUZZ_DIR") else { return };
        let ts = std::fs::read(format!("{dir}/ts.ts")).unwrap();
        let init = std::fs::read(format!("{dir}/init.mp4")).unwrap();
        let seg = std::fs::read(format!("{dir}/seg.m4s")).unwrap();
        let mut x: u64 = 0x2545_f491_4f6c_dd1d;
        let mut rnd = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n.max(1) as u64) as usize
        };
        static WHERE: std::sync::Mutex<std::collections::BTreeMap<String, usize>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
        std::panic::set_hook(Box::new(|info| {
            let at = info.location().map_or_default(|l| format!("{}:{}", l.file(), l.line()));
            let msg = info.payload().downcast_ref::<String>().cloned().or_else(|| info.payload().downcast_ref::<&str>().map(|s| (*s).to_owned())).unwrap_or_default();
            *WHERE.lock().unwrap().entry(format!("{at} {}", msg.chars().take(80).collect::<String>())).or_default() += 1;
        }));
        let mut panics = std::collections::BTreeMap::<&str, usize>::new();
        let rounds: usize = std::env::var("SECOUSSE_FUZZ_ROUNDS").ok().and_then(|r| r.parse().ok()).unwrap_or(3000);
        for round in 0..rounds {
            let (kind, mut data, mut init_data) = match round % 3 {
                0 => ("ts", ts.clone(), None),
                1 => ("fmp4 segment", seg.clone(), Some(init.clone())),
                _ => ("fmp4 init", seg.clone(), Some(init.clone())),
            };
            let target = if kind == "fmp4 init" { init_data.as_mut().unwrap() } else { &mut data };
            match rnd(3) {
                0 => target.truncate(rnd(target.len())),
                1 => {
                    for _ in 0..=rnd(20) {
                        let i = rnd(target.len());
                        target[i] = rnd(256) as u8;
                    }
                }
                _ => {
                    let i = rnd(target.len());
                    target.truncate(i);
                    target.extend((0..rnd(64)).map(|_| rnd(256) as u8));
                }
            }
            let ok = std::panic::catch_unwind(|| {
                let _ = super::demux(&data, init_data.as_deref());
                if let Some(i) = init_data.as_deref() {
                    let mut s = super::Fmp4Stream::new(i);
                    s.push(&data);
                }
                let mut t = super::TsStream::default();
                t.push(&data);
                t.finish();
            });
            if ok.is_err() {
                *panics.entry(kind).or_default() += 1;
            }
        }
        let _ = std::panic::take_hook();
        println!("panics out of {} each: {panics:?}", rounds / 3);
        println!("where: {:?}", WHERE.lock().unwrap());
        assert!(panics.is_empty(), "{panics:?}");
    }
}
