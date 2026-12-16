//! QuickTime (`.mov`) to MP4 for ProPresenter, which opens `.mov` files but does not play them well.
//!
//! Most movies people drop (an iPhone clip, a screen recording, an export from an editor) hold H.264 or HEVC video and AAC sound. An MP4
//! holds the very same video and sound, so those are *re-wrapped* with nothing re-encoded: the picture and sound are byte for byte the
//! same, it takes a moment, and it works on every computer with nothing installed. Movies that cannot be re-wrapped (ProRes, uncompressed
//! sound, ...) are re-encoded with `ffmpeg`, or on a Mac with the system's own `avconvert`, when one is installed. Without either, the
//! file is left out and the page says why.
//!
//! Everything read here is a file somebody dropped: no slice is taken without a bounds check, and a file that does not add up is refused.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

type R<T> = Result<T, String>;

/// How long a converter may run on one movie.
const CONVERTER_TIMEOUT: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, Debug)]
struct B {
    kind: [u8; 4],
    start: usize,
    body: usize,
    end: usize,
}

fn be16(d: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        d.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}
fn be32(d: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        d.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}
fn be64(d: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(
        d.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// The boxes of `d[from..to]`, one level deep. A box that runs past its parent, or is too short to hold its own header, is an error.
fn parse(d: &[u8], from: usize, to: usize) -> R<Vec<B>> {
    let damaged = || "it is damaged (its structure does not add up)".to_string();
    let to = to.min(d.len());
    let mut out = Vec::new();
    let mut at = from;
    while at < to {
        if d[at..to].iter().all(|b| *b == 0) {
            break; // some QuickTime files end with a few zero bytes
        }
        if to - at < 8 {
            return Err(damaged());
        }
        let size32 = be32(d, at).ok_or_else(damaged)?;
        let mut kind = [0u8; 4];
        kind.copy_from_slice(d.get(at + 4..at + 8).ok_or_else(damaged)?);
        let (header, size) = match size32 {
            0 => (8usize, to - at),
            1 => (
                16usize,
                usize::try_from(be64(d, at + 8).ok_or_else(damaged)?).map_err(|_| damaged())?,
            ),
            n => (8usize, n as usize),
        };
        let end = at.checked_add(size).ok_or_else(damaged)?;
        if size < header || end > to {
            return Err(damaged());
        }
        out.push(B {
            kind,
            start: at,
            body: at + header,
            end,
        });
        at = end;
    }
    Ok(out)
}

fn find(boxes: &[B], kind: &[u8; 4]) -> Option<B> {
    boxes.iter().find(|b| &b.kind == kind).copied()
}

fn raw(d: &[u8], b: &B) -> Vec<u8> {
    d[b.start..b.end].to_vec()
}

/// A box made of its parts.
fn mk(kind: &[u8; 4], parts: &[&[u8]]) -> Vec<u8> {
    let size: usize = 8 + parts.iter().map(|p| p.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    out.extend_from_slice(&u32::try_from(size).unwrap_or(u32::MAX).to_be_bytes());
    out.extend_from_slice(kind);
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn four(k: &[u8; 4]) -> String {
    String::from_utf8_lossy(k).trim().to_string()
}

/// Is this a QuickTime movie (a `qt  ` file, or an old one with a movie but no `ftyp` at all)?
pub fn is_quicktime(d: &[u8]) -> bool {
    let Ok(top) = parse(d, 0, d.len()) else {
        return false;
    };
    match find(&top, b"ftyp") {
        Some(f) => d.get(f.body..f.body + 4) == Some(b"qt  "),
        None => find(&top, b"moov").is_some(),
    }
}

/// What came of looking at a movie.
pub enum Prepared {
    /// Already an MP4 (or not a QuickTime movie): use the file as it is.
    AsIs,
    /// Re-wrapped as an MP4. `dropped` names what was left behind (a timecode track, say); picture and sound are untouched.
    Rewrapped {
        bytes: Vec<u8>,
        dropped: Vec<String>,
    },
    /// A QuickTime movie that cannot simply be re-wrapped; the reason is for the person.
    NeedsEncoding(String),
}

/// Re-wrap a QuickTime movie as an MP4 when its picture and sound allow it.
pub fn prepare(d: &[u8]) -> Prepared {
    if !is_quicktime(d) {
        return Prepared::AsIs;
    }
    match rewrap(d) {
        Ok((bytes, dropped)) => Prepared::Rewrapped { bytes, dropped },
        Err(why) => Prepared::NeedsEncoding(why),
    }
}

fn rewrap(d: &[u8]) -> R<(Vec<u8>, Vec<String>)> {
    if d.len() >= u32::MAX as usize - 1_000_000 {
        return Err("it is too large to re-wrap".into());
    }
    let top = parse(d, 0, d.len())?;
    if top.iter().any(|b| &b.kind == b"moof") {
        return Err("it is a fragmented movie".into());
    }
    let moovs: Vec<B> = top.iter().filter(|b| &b.kind == b"moov").copied().collect();
    let [moov] = moovs.as_slice() else {
        return Err("it does not have exactly one movie header".into());
    };
    let mdats: Vec<B> = top.iter().filter(|b| &b.kind == b"mdat").copied().collect();
    if mdats.is_empty() {
        return Err("it holds no picture or sound data".into());
    }
    let ftyp = mk(b"ftyp", &[b"mp42", &[0; 4], b"mp42", b"isom"]);

    // The first pass finds how long the new movie header is; the media data follows it, so every chunk offset moves by a known amount.
    let mut dropped = Vec::new();
    let first = build_moov(d, moov, &|o| Ok(o), &mut dropped)?;
    let mut spans = Vec::new(); // (old start, old end, new start) of each media data body
    let mut headers = Vec::new();
    let mut at = ftyp.len() + first.len();
    for m in &mdats {
        let len = m.end - m.body;
        let header = if len + 8 <= u32::MAX as usize {
            mk_header(b"mdat", len + 8)
        } else {
            return Err("its media data is too large to re-wrap".into());
        };
        spans.push((m.body as u64, m.end as u64, (at + header.len()) as u64));
        at += header.len() + len;
        headers.push(header);
    }
    let map = |old: u64| -> R<u64> {
        spans
            .iter()
            .find(|(s, e, _)| old >= *s && old < *e)
            .map(|(s, _, n)| n + (old - s))
            .ok_or_else(|| "a part of its sound or picture points outside its data".to_string())
    };
    let mut dropped_again = Vec::new();
    let moov_bytes = build_moov(d, moov, &map, &mut dropped_again)?;
    if moov_bytes.len() != first.len() {
        return Err("the new movie header changed size".into());
    }
    let mut out = Vec::with_capacity(at);
    out.extend_from_slice(&ftyp);
    out.extend_from_slice(&moov_bytes);
    for (m, h) in mdats.iter().zip(&headers) {
        out.extend_from_slice(h);
        out.extend_from_slice(&d[m.body..m.end]);
    }
    dropped_again.dedup();
    Ok((out, dropped_again))
}

fn mk_header(kind: &[u8; 4], size: usize) -> Vec<u8> {
    let mut h = u32::try_from(size)
        .unwrap_or(u32::MAX)
        .to_be_bytes()
        .to_vec();
    h.extend_from_slice(kind);
    h
}

enum Trak {
    Kept { bytes: Vec<u8>, video: bool },
    Dropped(String),
}

fn build_moov(
    d: &[u8],
    moov: &B,
    map: &dyn Fn(u64) -> R<u64>,
    dropped: &mut Vec<String>,
) -> R<Vec<u8>> {
    let kids = parse(d, moov.body, moov.end)?;
    let mvhd = find(&kids, b"mvhd").ok_or("it has no movie header")?;
    let mut out = raw(d, &mvhd);
    let mut videos = 0;
    for t in kids.iter().filter(|b| &b.kind == b"trak") {
        match build_trak(d, t, map)? {
            Trak::Kept { bytes, video } => {
                out.extend_from_slice(&bytes);
                videos += usize::from(video);
            }
            Trak::Dropped(what) => dropped.push(what),
        }
    }
    if videos == 0 {
        return Err("it has no picture track".into());
    }
    Ok(mk(b"moov", &[&out]))
}

fn build_trak(d: &[u8], t: &B, map: &dyn Fn(u64) -> R<u64>) -> R<Trak> {
    let missing = |what: &str| format!("a track has no {what}");
    let kids = parse(d, t.body, t.end)?;
    let tkhd = find(&kids, b"tkhd").ok_or_else(|| missing("header"))?;
    let mdia = find(&kids, b"mdia").ok_or_else(|| missing("media"))?;
    let mkids = parse(d, mdia.body, mdia.end)?;
    let mdhd = find(&mkids, b"mdhd").ok_or_else(|| missing("time scale"))?;
    let hdlr = find(&mkids, b"hdlr").ok_or_else(|| missing("type"))?;
    let minf = find(&mkids, b"minf").ok_or_else(|| missing("media information"))?;
    let handler = d
        .get(hdlr.body + 8..hdlr.body + 12)
        .ok_or_else(|| missing("type"))?;
    let video = match handler {
        b"vide" => true,
        b"soun" => false,
        other => {
            let name = match other {
                b"tmcd" => "timecode".to_string(),
                b"text" | b"sbtl" | b"clcp" | b"subt" => "subtitle or caption".to_string(),
                b"meta" | b"mebx" | b"data" => "metadata".to_string(),
                o => four(&[o[0], o[1], o[2], o[3]]),
            };
            return Ok(Trak::Dropped(format!("a {name} track")));
        }
    };
    let minf_kids = parse(d, minf.body, minf.end)?;
    let stbl = find(&minf_kids, b"stbl").ok_or_else(|| missing("sample table"))?;
    let stbl_kids = parse(d, stbl.body, stbl.end)?;
    let stsd = find(&stbl_kids, b"stsd").ok_or_else(|| missing("sample description"))?;
    if be32(d, stsd.body + 4) != Some(1) {
        return Err("a track holds more than one kind of picture or sound".into());
    }
    let entry_start = stsd.body + 8;
    let entry_len = be32(d, entry_start).ok_or_else(|| missing("sample description"))? as usize;
    let entry_end = entry_start
        .checked_add(entry_len)
        .filter(|e| *e <= stsd.end && entry_len >= 16)
        .ok_or("a sample description is damaged")?;
    let entry = &d[entry_start..entry_end];
    let new_entry = if video {
        video_entry(entry)?
    } else {
        audio_entry(entry)?
    };
    let stsd_new = mk(b"stsd", &[&[0; 4], &1u32.to_be_bytes(), &new_entry]);

    let mut stbl_out = Vec::new();
    for k in &stbl_kids {
        match &k.kind {
            b"stsd" => stbl_out.extend_from_slice(&stsd_new),
            b"stts" | b"ctts" | b"cslg" | b"stss" | b"stsc" | b"stsz" | b"stz2" | b"sdtp"
            | b"sbgp" | b"sgpd" => stbl_out.extend_from_slice(&raw(d, k)),
            b"stco" => stbl_out.extend_from_slice(&map_offsets(d, k, 4, map)?),
            b"co64" => stbl_out.extend_from_slice(&map_offsets(d, k, 8, map)?),
            _ => {}
        }
    }
    let media_header = if video {
        mk(b"vmhd", &[&[0, 0, 0, 1], &[0; 8]])
    } else {
        mk(b"smhd", &[&[0; 8]])
    };
    let url = mk(b"url ", &[&[0, 0, 0, 1]]);
    let dref = mk(b"dref", &[&[0; 4], &1u32.to_be_bytes(), &url]);
    let dinf = mk(b"dinf", &[&dref]);
    let stbl_new = mk(b"stbl", &[&stbl_out]);
    let minf_new = mk(b"minf", &[&media_header, &dinf, &stbl_new]);
    let name: &[u8] = if video {
        b"VideoHandler\0"
    } else {
        b"SoundHandler\0"
    };
    let hdlr_new = mk(
        b"hdlr",
        &[
            &[0; 8],
            if video { b"vide" } else { b"soun" },
            &[0; 12],
            name,
        ],
    );
    let mdia_new = mk(b"mdia", &[&raw(d, &mdhd), &hdlr_new, &minf_new]);
    let edts = find(&kids, b"edts").map(|b| raw(d, &b)).unwrap_or_default();
    Ok(Trak::Kept {
        bytes: mk(b"trak", &[&raw(d, &tkhd), &edts, &mdia_new]),
        video,
    })
}

/// A `stco` (width 4) or `co64` (width 8) box with every offset moved to where its data now is.
fn map_offsets(d: &[u8], b: &B, width: usize, map: &dyn Fn(u64) -> R<u64>) -> R<Vec<u8>> {
    let bad = || "a chunk table is damaged".to_string();
    let count = be32(d, b.body + 4).ok_or_else(bad)? as usize;
    let table = b.body + 8;
    let need = count.checked_mul(width).ok_or_else(bad)?;
    if table.checked_add(need).ok_or_else(bad)? > b.end {
        return Err(bad());
    }
    let mut body = Vec::with_capacity(8 + need);
    body.extend_from_slice(&d[b.body..b.body + 8]);
    for i in 0..count {
        let old = if width == 4 {
            u64::from(be32(d, table + i * 4).ok_or_else(bad)?)
        } else {
            be64(d, table + i * 8).ok_or_else(bad)?
        };
        let new = map(old)?;
        if width == 4 {
            let n = u32::try_from(new)
                .map_err(|_| "its data sits too far into the file".to_string())?;
            body.extend_from_slice(&n.to_be_bytes());
        } else {
            body.extend_from_slice(&new.to_be_bytes());
        }
    }
    Ok(mk(if width == 4 { b"stco" } else { b"co64" }, &[&body]))
}

/// The picture description of an MP4: H.264 or HEVC only, with the decoder settings it needs.
fn video_entry(e: &[u8]) -> R<Vec<u8>> {
    let mut kind = [0u8; 4];
    kind.copy_from_slice(e.get(4..8).ok_or("a picture description is damaged")?);
    let (config, label): (&[u8; 4], &str) = match &kind {
        b"avc1" | b"avc3" => (b"avcC", "H.264"),
        b"hvc1" | b"hev1" => (b"hvcC", "HEVC"),
        other => {
            return Err(format!(
                "its picture is {} video, which an MP4 cannot hold as it is",
                crate::graphics::codec_name(other)
            ))
        }
    };
    let _ = label;
    if e.len() < 86 {
        return Err("a picture description is damaged".into());
    }
    let mut head = e[8..86].to_vec();
    head[8..24].fill(0); // QuickTime's version, vendor and quality settings: zero in an MP4
    let kids = parse(e, 86, e.len())?;
    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut has_config = false;
    for k in &kids {
        let body = &e[k.body..k.end];
        match &k.kind {
            c if c == config => {
                has_config = true;
                parts.push(raw(e, k));
            }
            b"pasp" | b"clap" | b"btrt" => parts.push(raw(e, k)),
            b"colr" => {
                if body.get(0..4) == Some(b"nclc") && body.len() >= 10 {
                    parts.push(mk(b"colr", &[b"nclx", &body[4..10], &[0]]));
                } else if matches!(body.get(0..4), Some(b"nclx" | b"prof" | b"rICC")) {
                    parts.push(raw(e, k));
                }
            }
            _ => {}
        }
    }
    if !has_config {
        return Err("its picture has no decoder settings".into());
    }
    let mut all: Vec<&[u8]> = vec![&head];
    all.extend(parts.iter().map(Vec::as_slice));
    Ok(mk(&kind, &all))
}

/// The sound description of an MP4: AAC only, in the plain form (QuickTime wraps it a second way).
fn audio_entry(e: &[u8]) -> R<Vec<u8>> {
    let mut kind = [0u8; 4];
    kind.copy_from_slice(e.get(4..8).ok_or("a sound description is damaged")?);
    if &kind != b"mp4a" {
        return Err(format!(
            "its sound is {}, which an MP4 cannot hold as it is",
            four(&kind)
        ));
    }
    if e.len() < 36 {
        return Err("a sound description is damaged".into());
    }
    let start = match be16(e, 16) {
        Some(0) => 36,
        Some(1) => 52,
        _ => return Err("its sound is stored in a form an MP4 cannot hold".into()),
    };
    let kids = parse(e, start, e.len())?;
    let mut esds = find(&kids, b"esds").map(|b| raw(e, &b));
    if esds.is_none() {
        if let Some(wave) = find(&kids, b"wave") {
            esds = find(&parse(e, wave.body, wave.end)?, b"esds").map(|b| raw(e, &b));
        }
    }
    let esds = esds.ok_or("its sound is not AAC")?;
    let mut head = e[8..16].to_vec();
    head.extend_from_slice(&[0; 8]); // version 0, no vendor
    head.extend_from_slice(&e[24..26]); // channels
    head.extend_from_slice(&[0, 16, 0, 0, 0, 0]); // 16 bits, no compression
    head.extend_from_slice(&e[32..36]); // sample rate
    Ok(mk(b"mp4a", &[&head, &esds]))
}

// ------------------------------------------------------------------------------------------------------------ re-encoding

/// A converter this computer has, if any: `ffmpeg` (found on the path and where Homebrew puts it), or on a Mac the system's `avconvert`.
fn converters() -> Vec<(&'static str, PathBuf)> {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
        dirs.push(PathBuf::from(extra));
    }
    if let Some(dir) = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(Path::to_path_buf))
    {
        dirs.insert(0, dir);
    }
    let exe = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    for dir in dirs {
        let candidate = dir.join(exe);
        if candidate.is_file() && !out.iter().any(|(_, p)| p == &candidate) {
            out.push(("ffmpeg", candidate));
        }
    }
    if cfg!(target_os = "macos") && Path::new("/usr/bin/avconvert").is_file() {
        out.push(("avconvert", PathBuf::from("/usr/bin/avconvert")));
    }
    out
}

/// Does this computer have anything that can re-encode a movie?
pub fn can_encode() -> bool {
    !converters().is_empty()
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(mut command: Command) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) => {
                if started.elapsed() > CONVERTER_TIMEOUT {
                    let _ = child.kill();
                    let _ = child.wait();
                    return false;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(_) => return false,
        }
    }
}

/// Re-encode a movie as H.264 and AAC in an MP4 with the converter this computer has. `Err` says why not, for the person.
pub fn encode(input: &[u8], extension: &str) -> R<Vec<u8>> {
    encode_with(converters(), input, extension)
}

fn encode_with(tools: Vec<(&'static str, PathBuf)>, input: &[u8], extension: &str) -> R<Vec<u8>> {
    if tools.is_empty() {
        return Err("a movie like this has to be converted first, and this computer has no video converter (install ffmpeg, or convert it to an H.264 MP4 yourself)".into());
    }
    let scratch = std::env::temp_dir().join(format!("versevision-movie-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&scratch).map_err(|e| format!("no room to convert it ({e})"))?;
    let scratch = Scratch(scratch);
    let ext: String = extension
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(5)
        .collect();
    let source = scratch
        .0
        .join(format!("in.{}", if ext.is_empty() { "mov" } else { &ext }));
    fs::write(&source, input).map_err(|e| format!("no room to convert it ({e})"))?;
    for (name, tool) in tools {
        let out = scratch.0.join(if name == "avconvert" {
            "out.m4v"
        } else {
            "out.mp4"
        });
        let _ = fs::remove_file(&out);
        let mut command = Command::new(&tool);
        if name == "ffmpeg" {
            command
                .args(["-nostdin", "-v", "error", "-y", "-i"])
                .arg(&source)
                .args([
                    "-map",
                    "0:v:0",
                    "-map",
                    "0:a:0?",
                    "-sn",
                    "-dn",
                    "-c:v",
                    "libx264",
                    "-crf",
                    "18",
                    "-preset",
                    "medium",
                    "-pix_fmt",
                    "yuv420p",
                    "-c:a",
                    "aac",
                    "-b:a",
                    "192k",
                    "-movflags",
                    "+faststart",
                ])
                .arg(&out);
        } else {
            command
                .args(["--preset", "PresetHighestQuality", "--source"])
                .arg(&source)
                .arg("--output")
                .arg(&out)
                .arg("--replace");
        }
        if run(command) {
            if let Ok(bytes) = fs::read(&out) {
                if !bytes.is_empty() {
                    return Ok(bytes);
                }
            }
        }
    }
    Err("the video converter on this computer could not convert it".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The converter tests make scratch folders in the shared temp folder, and one of them counts them: they take turns.
    static TURN: Mutex<()> = Mutex::new(());

    #[test]
    fn without_a_converter_the_reason_says_what_to_do() {
        let why = encode_with(Vec::new(), b"x", "mov").unwrap_err();
        assert!(
            why.contains("no video converter") && why.contains("ffmpeg"),
            "{why}"
        );
    }

    #[test]
    fn a_converter_that_fails_or_makes_nothing_is_reported_and_leaves_no_files() {
        let _turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = fs::read_dir(std::env::temp_dir())
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .starts_with("versevision-movie-")
                    })
                    .count()
            })
            .unwrap_or(0);
        for tool in ["/bin/false", "/bin/true"] {
            if Path::new(tool).is_file() {
                let why = encode_with(vec![("ffmpeg", PathBuf::from(tool))], b"not a movie", "mov")
                    .unwrap_err();
                assert!(why.contains("could not convert"), "{tool}: {why}");
            }
        }
        let after = fs::read_dir(std::env::temp_dir())
            .map(|d| {
                d.filter_map(|e| e.ok())
                    .filter(|e| {
                        e.file_name()
                            .to_string_lossy()
                            .starts_with("versevision-movie-")
                    })
                    .count()
            })
            .unwrap_or(0);
        assert!(after <= before, "scratch folders were left behind");
    }

    #[test]
    fn strange_extensions_cannot_name_a_path() {
        let _turn = TURN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let why = encode_with(
            vec![("ffmpeg", PathBuf::from("/bin/false"))],
            b"x",
            "../../etc/passwd",
        )
        .unwrap_err();
        assert!(why.contains("could not convert"));
    }
}
