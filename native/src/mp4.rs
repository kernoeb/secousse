//! The parts of fragmented MP4 a Twitch segment needs: the init segment's
//! tracks and codec boxes, and each fragment's samples (`moof`/`trun`).

#[derive(Clone, Debug, Default)]
pub struct Track {
    pub id: u32,
    pub timescale: u32,
    pub video: bool,
    /// Sample entry fourcc: `avc1`, `hev1`, `hvc1`, `mp4a`.
    pub codec: [u8; 4],
    pub width: u16,
    pub height: u16,
    pub channels: u16,
    pub sample_rate: u32,
    /// `avcC`/`hvcC` for video, the `esds` payload for audio.
    pub config_box: [u8; 4],
    pub config: Vec<u8>,
    pub default_duration: u32,
    pub default_size: u32,
    pub default_flags: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct Sample {
    pub track: u32,
    pub dts: i64,
    pub cto: i64,
    pub duration: u32,
    pub offset: usize,
    pub size: usize,
    pub sync: bool,
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// Boxes in `b`: (type, start of the box, start of its payload, end).
pub fn boxes(b: &[u8]) -> Vec<([u8; 4], usize, usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at + 8 <= b.len() {
        let Some(size) = u32_at(b, at) else { break };
        let kind: [u8; 4] = b.get(at + 4..at + 8).and_then(|k| k.try_into().ok()).unwrap_or_default();
        let (header, len) = match size {
            1 => (16, u64_at(b, at + 8).and_then(|l| usize::try_from(l).ok()).unwrap_or(0)),
            0 => (8, b.len() - at),
            n => (8, n as usize),
        };
        if len < header || at.checked_add(len).is_none_or(|end| end > b.len()) {
            break;
        }
        out.push((kind, at, at + header, at + len));
        at += len;
    }
    out
}

fn child<'a>(b: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(b).into_iter().find(|(k, ..)| k == kind).and_then(|(_, _, p, e)| b.get(p..e))
}

/// The tracks of an init segment (`ftyp` + `moov`).
pub fn parse_init(b: &[u8]) -> Vec<Track> {
    let Some(moov) = child(b, b"moov") else { return Vec::new() };
    let mut tracks = Vec::new();
    for (kind, _, p, e) in boxes(moov) {
        if &kind != b"trak" {
            continue;
        }
        if let Some(t) = moov.get(p..e).and_then(parse_trak) {
            tracks.push(t);
        }
    }
    if let Some(mvex) = child(moov, b"mvex") {
        for (kind, _, p, e) in boxes(mvex) {
            if &kind != b"trex" {
                continue;
            }
            let Some(x) = mvex.get(p..e) else { continue };
            let id = u32_at(x, 4).unwrap_or(0);
            if let Some(t) = tracks.iter_mut().find(|t| t.id == id) {
                t.default_duration = u32_at(x, 12).unwrap_or(0);
                t.default_size = u32_at(x, 16).unwrap_or(0);
                t.default_flags = u32_at(x, 20).unwrap_or(0);
            }
        }
    }
    tracks
}

fn parse_trak(trak: &[u8]) -> Option<Track> {
    let tkhd = child(trak, b"tkhd")?;
    let id = if *tkhd.first()? == 1 { u32_at(tkhd, 20)? } else { u32_at(tkhd, 12)? };
    let mdia = child(trak, b"mdia")?;
    let mdhd = child(mdia, b"mdhd")?;
    let timescale = if *mdhd.first()? == 1 { u32_at(mdhd, 20)? } else { u32_at(mdhd, 12)? };
    let hdlr = child(mdia, b"hdlr")?;
    let handler = hdlr.get(8..12)?;
    let stsd = child(child(child(mdia, b"minf")?, b"stbl")?, b"stsd")?;
    let entries = stsd.get(8..)?;
    let (codec, _, p, e) = *boxes(entries).first()?;
    let entry = entries.get(p..e)?;
    let mut t = Track { id, timescale, codec, ..Default::default() };
    match handler {
        b"vide" => {
            t.video = true;
            t.width = u16_at(entry, 24)?;
            t.height = u16_at(entry, 26)?;
            for (k, _, cp, ce) in boxes(entry.get(78..)?) {
                if &k == b"avcC" || &k == b"hvcC" {
                    t.config_box = k;
                    t.config = entry.get(78 + cp..78 + ce)?.to_vec();
                }
            }
        }
        b"soun" => {
            t.channels = u16_at(entry, 16)?;
            t.sample_rate = u32_at(entry, 24)? >> 16;
            for (k, _, cp, ce) in boxes(entry.get(28..)?) {
                if &k == b"esds" {
                    t.config_box = k;
                    // Skip the full box's version and flags.
                    t.config = entry.get(28 + cp + 4..28 + ce)?.to_vec();
                }
            }
        }
        _ => return None,
    }
    Some(t)
}

/// Every sample of every fragment in a media segment, offsets into `b`.
pub fn parse_fragments(b: &[u8], tracks: &[Track]) -> Vec<Sample> {
    let mut out = Vec::new();
    for (kind, moof_start, p, e) in boxes(b) {
        if &kind != b"moof" {
            continue;
        }
        let Some(moof) = b.get(p..e) else { continue };
        for (k, _, tp, te) in boxes(moof) {
            if &k != b"traf" {
                continue;
            }
            if let Some(traf) = moof.get(tp..te) {
                parse_traf(traf, moof_start, tracks, &mut out);
            }
        }
    }
    out
}

fn parse_traf(traf: &[u8], moof_start: usize, tracks: &[Track], out: &mut Vec<Sample>) -> Option<()> {
    let tfhd = child(traf, b"tfhd")?;
    let flags = u32_at(tfhd, 0)? & 0x00ff_ffff;
    let id = u32_at(tfhd, 4)?;
    let track = tracks.iter().find(|t| t.id == id)?;
    let mut at = 8;
    let mut base = moof_start;
    if flags & 0x01 != 0 {
        base = usize::try_from(u64_at(tfhd, at)?).ok()?;
        at += 8;
    }
    if flags & 0x02 != 0 {
        at += 4;
    }
    let mut default_duration = track.default_duration;
    let mut default_size = track.default_size;
    let mut default_flags = track.default_flags;
    if flags & 0x08 != 0 {
        default_duration = u32_at(tfhd, at)?;
        at += 4;
    }
    if flags & 0x10 != 0 {
        default_size = u32_at(tfhd, at)?;
        at += 4;
    }
    if flags & 0x20 != 0 {
        default_flags = u32_at(tfhd, at)?;
    }
    let tfdt = child(traf, b"tfdt")?;
    // Decode times are below 2^63 ticks in practice; a corrupt one only skews timing.
    let mut dts = if *tfdt.first()? == 1 { u64_at(tfdt, 4)?.cast_signed() } else { i64::from(u32_at(tfdt, 4)?) };
    for (k, _, rp, re) in boxes(traf) {
        if &k != b"trun" {
            continue;
        }
        let Some(trun) = traf.get(rp..re) else { continue };
        let tflags = u32_at(trun, 0)? & 0x00ff_ffff;
        let count = u32_at(trun, 4)?;
        let mut at = 8;
        let mut offset = base;
        if tflags & 0x01 != 0 {
            // data_offset is a signed field.
            let delta = i64::from(u32_at(trun, at)?.cast_signed());
            offset = usize::try_from(i64::try_from(base).ok()?.checked_add(delta)?).ok()?;
            at += 4;
        }
        let mut first_flags = None;
        if tflags & 0x04 != 0 {
            first_flags = Some(u32_at(trun, at)?);
            at += 4;
        }
        for i in 0..count {
            let mut duration = default_duration;
            let mut size = default_size;
            let mut sflags = if i == 0 { first_flags.unwrap_or(default_flags) } else { default_flags };
            let mut cto = 0i64;
            if tflags & 0x100 != 0 {
                duration = u32_at(trun, at)?;
                at += 4;
            }
            if tflags & 0x200 != 0 {
                size = u32_at(trun, at)?;
                at += 4;
            }
            if tflags & 0x400 != 0 {
                sflags = u32_at(trun, at)?;
                at += 4;
            }
            if tflags & 0x800 != 0 {
                // Composition offsets are signed in version 1 of `trun`.
                cto = i64::from(u32_at(trun, at)?.cast_signed());
                at += 4;
            }
            out.push(Sample {
                track: id,
                dts,
                cto,
                duration,
                offset,
                size: size as usize,
                sync: sflags & 0x0001_0000 == 0,
            });
            dts = dts.saturating_add(i64::from(duration));
            offset = offset.saturating_add(size as usize);
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    /// `SECOUSSE_TEST_DIR` holds a real `init.mp4` and `seg.mp4` from Twitch.
    #[test]
    fn parses_a_twitch_segment() {
        let Ok(dir) = std::env::var("SECOUSSE_TEST_DIR") else { return };
        let init = std::fs::read(format!("{dir}/init.mp4")).unwrap();
        let seg = std::fs::read(format!("{dir}/seg.mp4")).unwrap();
        let tracks = super::parse_init(&init);
        for t in &tracks {
            println!("track {} {} ts={} {}x{} ch={} rate={} config {} {} bytes", t.id, String::from_utf8_lossy(&t.codec), t.timescale, t.width, t.height, t.channels, t.sample_rate, String::from_utf8_lossy(&t.config_box), t.config.len());
        }
        let samples = super::parse_fragments(&seg, &tracks);
        for id in tracks.iter().map(|t| t.id) {
            let s: Vec<_> = samples.iter().filter(|s| s.track == id).collect();
            let sync = s.iter().filter(|s| s.sync).count();
            let span: u64 = s.iter().map(|s| u64::from(s.duration)).sum();
            println!("track {id}: {} samples, {sync} sync, span {span} ticks, first dts {:?}, last end {}", s.len(), s.first().map(|s| s.dts), s.last().map_or(0, |s| s.offset + s.size));
        }
        assert!(tracks.iter().any(|t| t.video) && !samples.is_empty());
        assert!(samples.iter().all(|s| s.offset + s.size <= seg.len()));
    }
}
