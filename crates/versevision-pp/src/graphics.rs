//! Pictures and videos dropped next to (or instead of) sermon notes: read what ProPresenter needs to know about each file, copy the file
//! into ProPresenter's `Media/Assets` folder, and make one slide for each, in the shape ProPresenter itself writes (compare
//! `tests/fixtures`-free checks in the tests below: a slide is a blank presentation-slide action followed by a media action that points at
//! the file under `Media/Assets`, with the file's size and format).
//!
//! ProPresenter's network API cannot add media, so nothing here talks to it: the slides go into a NEW presentation file (or a copy of the
//! chosen one) exactly like verse and point slides do, and ProPresenter lists that file at once without restarting.

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use versevision_core::plan::{DecisionKind, NotesImportResult};

use crate::error::{PpError, Result};
use crate::errors::{VvError, VvResult};
use crate::model::{set_uuid, uuid_of};
use crate::pb::Message;
use crate::transport::{sha256_file, Transport};
use crate::writer::UuidSource;

/// What kind of media a file is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GraphicKind {
    Image,
    Video,
}

/// What ProPresenter wants to know about a video.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub duration: f64,
    pub frame_rate: f64,
    /// `h264`, `hevc`, `prores`...
    pub codec: String,
}

/// A picture or video that was dropped, read and ready to place.
#[derive(Debug, Clone)]
pub struct Graphic {
    /// 0.. in show order of the drop.
    pub id: usize,
    /// The path it was dropped with (folders and zip names included): only its last part is the file name used.
    pub path: String,
    pub name: String,
    pub kind: GraphicKind,
    pub bytes: Arc<Vec<u8>>,
    pub sha256: String,
    pub width: u32,
    pub height: u32,
    pub video: Option<VideoInfo>,
    /// What was done to the file on the way in (a movie made into an MP4), for the review.
    pub note: Option<String>,
}

/// Why a dropped file could not be read straight away.
pub enum ReadError {
    /// The file is a movie that cannot just be re-wrapped as an MP4; it gets the bytes back so a converter can try.
    NeedsEncoding { why: String, bytes: Vec<u8> },
    /// Not usable; the page shows this.
    Failed(String),
}

/// `clip.mov` -> `clip.mp4`; anything else unchanged.
fn mp4_name(path: &str) -> String {
    match path.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("mov") => format!("{stem}.mp4"),
        _ => path.to_string(),
    }
}

impl Graphic {
    /// Read one dropped file. The error says why it is not a usable picture or video (the page shows it). A QuickTime movie is made into an
    /// MP4 first (re-wrapped, or re-encoded with a converter when it has to be).
    pub fn read(
        id: usize,
        path: &str,
        kind: GraphicKind,
        bytes: Vec<u8>,
    ) -> std::result::Result<Graphic, String> {
        match Self::read_quick(id, path, kind, bytes) {
            Ok(g) => Ok(g),
            Err(ReadError::Failed(why)) => Err(why),
            Err(ReadError::NeedsEncoding { why, bytes }) => {
                Self::read_encoded(id, path, &bytes, &why)
            }
        }
    }

    /// Like [`Graphic::read`], but a movie that needs a converter comes back as [`ReadError::NeedsEncoding`] (a converter can take minutes).
    pub fn read_quick(
        id: usize,
        path: &str,
        kind: GraphicKind,
        bytes: Vec<u8>,
    ) -> std::result::Result<Graphic, ReadError> {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        if kind == GraphicKind::Image {
            let (w, h) = image_size(&bytes).ok_or_else(|| {
                ReadError::Failed(format!("{name} is not a picture VerseVision can read (a PNG, JPEG, GIF, BMP or TIFF file); it is left out"))
            })?;
            if !image_is_whole(&bytes) {
                return Err(ReadError::Failed(format!(
                    "{name} looks cut off or damaged (the file ends too early); it is left out"
                )));
            }
            return Ok(Self::build(id, path, kind, bytes, (w, h, None), None));
        }
        let (bytes, note) = match crate::mov::prepare(&bytes) {
            crate::mov::Prepared::AsIs => (bytes, None),
            crate::mov::Prepared::Rewrapped {
                bytes: wrapped,
                dropped,
            } => {
                let mut note =
                    "Converted from MOV to MP4 (picture and sound untouched)".to_string();
                if !dropped.is_empty() {
                    note.push_str(&format!("; left behind: {}", dropped.join(", ")));
                }
                (wrapped, Some(note))
            }
            crate::mov::Prepared::NeedsEncoding(why) => {
                return Err(ReadError::NeedsEncoding { why, bytes })
            }
        };
        Self::finish_video(id, path, &name, bytes, note)
    }

    /// A movie a converter has to re-encode: do it, then read the MP4 it made.
    pub fn read_encoded(
        id: usize,
        path: &str,
        bytes: &[u8],
        why: &str,
    ) -> std::result::Result<Graphic, String> {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let ext = name.rsplit_once('.').map(|(_, e)| e).unwrap_or("mov");
        let encoded = crate::mov::encode(bytes, ext)
            .map_err(|e| format!("{name}: {why}. {e}; it is left out"))?;
        let note = "Converted to an H.264 MP4 (re-encoded, so it took a while)".to_string();
        Self::finish_video(id, path, &name, encoded, Some(note)).map_err(|e| match e {
            ReadError::Failed(m) => m,
            ReadError::NeedsEncoding { why, .. } => format!("{name}: {why}; it is left out"),
        })
    }

    fn finish_video(
        id: usize,
        path: &str,
        name: &str,
        bytes: Vec<u8>,
        note: Option<String>,
    ) -> std::result::Result<Graphic, ReadError> {
        let info = video_info(&bytes).ok_or_else(|| {
            ReadError::Failed(format!(
                "{name} is not an MP4 or MOV video VerseVision can read; it is left out"
            ))
        })?;
        Ok(Self::build(
            id,
            &mp4_name(path),
            GraphicKind::Video,
            bytes,
            (info.0, info.1, Some(info.2)),
            note,
        ))
    }

    fn build(
        id: usize,
        path: &str,
        kind: GraphicKind,
        bytes: Vec<u8>,
        (width, height, video): (u32, u32, Option<VideoInfo>),
        note: Option<String>,
    ) -> Graphic {
        let name = path.rsplit('/').next().unwrap_or(path).to_string();
        let sha256 = Sha256::digest(&bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        Graphic {
            id,
            path: path.to_string(),
            name,
            kind,
            bytes: Arc::new(bytes),
            sha256,
            width,
            height,
            video,
            note,
        }
    }

    /// The file's type as ProPresenter writes it in the slide (`png`, `JPG`).
    pub fn format(&self) -> String {
        self.name
            .rsplit_once('.')
            .map(|(_, e)| e.to_string())
            .unwrap_or_default()
    }
}

// ------------------------------------------------------------------------------------------------------------ reading files

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}
fn be16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_be_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}
fn le16(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from(u16::from_le_bytes(
        b.get(at..at + 2)?.try_into().ok()?,
    )))
}
fn be64(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(at..at + 8)?.try_into().ok()?))
}

/// Does a PNG, JPEG or GIF end the way a finished file does? (A download that stopped half way has a good header and no end.) BMP and TIFF
/// have no end marker to look for.
pub fn image_is_whole(b: &[u8]) -> bool {
    if b.starts_with(b"\x89PNG") {
        png_is_whole(b)
    } else if b.starts_with(b"\xff\xd8") {
        jpeg_is_whole(b)
    } else if b.starts_with(b"GIF8") {
        let end = b.iter().rposition(|x| *x != 0).map(|i| i + 1).unwrap_or(0);
        end > 0 && b[end - 1] == 0x3b
    } else {
        true
    }
}

/// Every chunk up to `IEND` is there (anything after `IEND` does not matter).
fn png_is_whole(b: &[u8]) -> bool {
    let mut at = 8usize;
    while let (Some(len), Some(kind)) = (be32(b, at), b.get(at + 4..at + 8)) {
        let Some(next) = at.checked_add(12).and_then(|n| n.checked_add(len as usize)) else {
            return false;
        };
        if next > b.len() {
            return false;
        }
        if kind == b"IEND" {
            return true;
        }
        at = next;
    }
    false
}

/// The marker segments are followed through the picture's data to the end-of-image marker. (A picture can carry a movie or other
/// data after that marker, and a small thumbnail inside also ends with one, so the end of the file is not what to look at.)
fn jpeg_is_whole(b: &[u8]) -> bool {
    let mut at = 2usize;
    loop {
        // find the next marker
        while b.get(at) == Some(&0xff) && b.get(at + 1) == Some(&0xff) {
            at += 1;
        }
        let (Some(0xff), Some(&marker)) = (b.get(at), b.get(at + 1)) else {
            return false;
        };
        match marker {
            0xd9 => return true,
            0x01 | 0xd0..=0xd7 | 0xd8 => at += 2,
            _ => {
                let Some(len) = be16(b, at + 2) else {
                    return false;
                };
                if len < 2 {
                    return false;
                }
                at += 2 + len as usize;
                if at > b.len() {
                    return false;
                }
                if marker == 0xda {
                    // the compressed data: a 0xff is part of it when stuffed (0xff 0x00) or a restart marker
                    loop {
                        match b.get(at) {
                            None => return false,
                            Some(0xff) => match b.get(at + 1) {
                                None => return false,
                                Some(0x00 | 0xd0..=0xd7 | 0xff) => {
                                    at += 1 + usize::from(b[at + 1] != 0xff)
                                }
                                Some(_) => break,
                            },
                            Some(_) => at += 1,
                        }
                    }
                }
            }
        }
    }
}

/// Width and height of a PNG, JPEG, GIF, BMP or TIFF, read from the file's own header (the file's contents decide, not its name).
pub fn image_size(b: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        (be32(b, 16)?, be32(b, 20)?)
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        (le16(b, 6)?, le16(b, 8)?)
    } else if b.starts_with(b"BM") {
        let w = le32(b, 18)? as i32;
        let h = le32(b, 22)? as i32;
        (w.unsigned_abs(), h.unsigned_abs())
    } else if b.starts_with(&[0xFF, 0xD8]) {
        jpeg_size(b)?
    } else if b.starts_with(b"II*\0") || b.starts_with(b"MM\0*") {
        tiff_size(b)?
    } else {
        return None;
    };
    (w > 0 && h > 0 && w <= 100_000 && h <= 100_000).then_some((w, h))
}

fn jpeg_size(b: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    while at + 4 <= b.len() {
        if b[at] != 0xFF {
            at += 1;
            continue;
        }
        let marker = b[at + 1];
        if marker == 0xFF {
            at += 1;
            continue;
        }
        if (0xD0..=0xD9).contains(&marker) || marker == 0x01 {
            at += 2;
            continue;
        }
        let length = be16(b, at + 2)? as usize;
        let start_of_frame =
            (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker);
        if start_of_frame {
            return Some((be16(b, at + 7)?, be16(b, at + 5)?));
        }
        at += 2 + length;
    }
    None
}

fn tiff_size(b: &[u8]) -> Option<(u32, u32)> {
    let little = b.starts_with(b"II");
    let u16_at = |at| if little { le16(b, at) } else { be16(b, at) };
    let u32_at = |at| if little { le32(b, at) } else { be32(b, at) };
    let ifd = u32_at(4)? as usize;
    let count = u16_at(ifd)? as usize;
    let (mut width, mut height) = (None, None);
    for entry in 0..count.min(200) {
        let at = ifd + 2 + entry * 12;
        let tag = u16_at(at)?;
        let kind = u16_at(at + 2)?;
        let value = match kind {
            3 => u16_at(at + 8)?,
            4 => u32_at(at + 8)?,
            _ => continue,
        };
        match tag {
            256 => width = Some(value),
            257 => height = Some(value),
            _ => {}
        }
    }
    Some((width?, height?))
}

struct BoxRef<'a> {
    kind: [u8; 4],
    body: &'a [u8],
}

fn boxes(data: &[u8]) -> Vec<BoxRef<'_>> {
    let mut out = Vec::new();
    let mut at = 0usize;
    while at + 8 <= data.len() {
        let size32 = be32(data, at).unwrap_or(0) as u64;
        let mut kind = [0u8; 4];
        kind.copy_from_slice(&data[at + 4..at + 8]);
        let (header, size) = match size32 {
            1 => (16usize, be64(data, at + 8).unwrap_or(0)),
            0 => (8usize, (data.len() - at) as u64),
            n => (8usize, n),
        };
        if size < header as u64 || at as u64 + size > data.len() as u64 {
            break;
        }
        out.push(BoxRef {
            kind,
            body: &data[at + header..at + size as usize],
        });
        at += size as usize;
    }
    out
}

fn child<'a>(parent: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(parent)
        .into_iter()
        .find(|b| &b.kind == kind)
        .map(|b| b.body)
}

/// Width, height and what ProPresenter records of an MP4 or MOV: the length, the frame rate and the codec of its first video track.
pub fn video_info(b: &[u8]) -> Option<(u32, u32, VideoInfo)> {
    let top = boxes(b);
    top.iter()
        .find(|x| &x.kind == b"ftyp" || &x.kind == b"moov")?;
    let moov = top.iter().find(|x| &x.kind == b"moov")?.body;
    let mvhd = child(moov, b"mvhd")?;
    let version = *mvhd.first()?;
    let (timescale, duration) = if version == 1 {
        (be32(mvhd, 20)?, be64(mvhd, 24)?)
    } else {
        (be32(mvhd, 12)?, u64::from(be32(mvhd, 16)?))
    };
    if timescale == 0 {
        return None;
    }
    let seconds = duration as f64 / f64::from(timescale);
    for trak in boxes(moov).into_iter().filter(|x| &x.kind == b"trak") {
        let Some(mdia) = child(trak.body, b"mdia") else {
            continue;
        };
        let handler = child(mdia, b"hdlr")?;
        if handler.get(8..12) != Some(b"vide") {
            continue;
        }
        let tkhd = child(trak.body, b"tkhd")?;
        let at = if *tkhd.first()? == 1 { 88 } else { 76 };
        let (width, height) = (be32(tkhd, at)? >> 16, be32(tkhd, at + 4)? >> 16);
        let minf = child(mdia, b"minf")?;
        let stbl = child(minf, b"stbl")?;
        let codec = child(stbl, b"stsd")
            .and_then(|stsd| stsd.get(12..16))
            .map(codec_name)
            .unwrap_or_else(|| "h264".to_string());
        let frame_rate = child(stbl, b"stts")
            .and_then(|stts| {
                let entries = be32(stts, 4)? as usize;
                let mut samples = 0u64;
                for entry in 0..entries.min(100_000) {
                    samples += u64::from(be32(stts, 8 + entry * 8)?);
                }
                (seconds > 0.0 && samples > 0).then(|| samples as f64 / seconds)
            })
            .unwrap_or(30.0);
        if width == 0 || height == 0 || seconds <= 0.0 {
            return None;
        }
        return Some((
            width,
            height,
            VideoInfo {
                duration: seconds,
                frame_rate,
                codec,
            },
        ));
    }
    None
}

pub(crate) fn codec_name(four: &[u8]) -> String {
    match four {
        b"avc1" | b"avc3" => "h264".into(),
        b"hvc1" | b"hev1" => "hevc".into(),
        b"mp4v" => "mpeg4".into(),
        b"apch" | b"apcn" | b"apcs" | b"apco" | b"ap4h" | b"ap4x" => "prores".into(),
        other => String::from_utf8_lossy(other).trim().to_lowercase(),
    }
}

// ------------------------------------------------------------------------------------------------------------ where it goes

/// Where in the generated slides a graphic goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "at", content = "passage", rename_all = "lowercase")]
pub enum Anchor {
    /// Before the first verse or point slide.
    Start,
    /// After the slides of this verse or point (the planner's `source_passage_index`). If it was switched off in the review the graphic
    /// follows the nearest earlier one that is still there.
    After(usize),
    /// After everything.
    End,
}

/// A graphic that is copied into ProPresenter's media folder and ready to become a slide.
#[derive(Debug, Clone)]
pub struct StagedGraphic {
    pub graphic: Graphic,
    pub anchor: Anchor,
    /// `Media/Assets/Name.png`: where ProPresenter finds it relative to its folder.
    pub relative_path: String,
    /// The full path of the copy on this computer.
    pub absolute_path: String,
    /// The name the copy has in the media folder (a number was added when another picture already had the name).
    pub stored_name: String,
    /// False when an identical file was already there and is reused.
    pub created: bool,
}

/// `file:///Users/me/Documents/ProPresenter/Media/Assets/A%20b.png` for `/Users/me/...` and `C:\Users\...`.
pub fn file_url(path: &str) -> String {
    let unified = path.replace('\\', "/");
    let rooted = if unified.starts_with('/') {
        unified
    } else {
        format!("/{unified}")
    };
    let mut out = String::from("file://");
    for byte in rooted.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(byte as char)
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn new_id(uuids: &mut dyn UuidSource) -> String {
    uuids.next_uuid().to_uppercase()
}

fn url_message(staged: &StagedGraphic, platform: &str) -> Message {
    let mut url = Message::new_named("rv.data.URL").expect("schema has URL");
    url.set_str("absolute_string", &file_url(&staged.absolute_path));
    url.set_enum("platform", platform);
    let local = url.msg_mut("local");
    local.set_enum("root", "ROOT_SHOW");
    local.set_str("path", &staged.relative_path);
    url
}

fn size_message(width: f64, height: f64) -> Message {
    let mut size = Message::new_named("rv.data.Graphics.Size").expect("schema has Size");
    size.set_f64("width", width);
    size.set_f64("height", height);
    size
}

/// The media element ProPresenter writes for a file.
fn media_element(staged: &StagedGraphic, platform: &str, uuids: &mut dyn UuidSource) -> Message {
    let graphic = &staged.graphic;
    let mut element = Message::new_named("rv.data.Media").expect("schema has Media");
    set_uuid(&mut element, &new_id(uuids));
    element.set_msg("url", url_message(staged, platform));
    element
        .msg_mut("metadata")
        .set_str("format", &graphic.format());
    let natural = size_message(f64::from(graphic.width), f64::from(graphic.height));
    let drawing_name = "drawing";
    let local_url = url_message(staged, platform);
    match graphic.kind {
        GraphicKind::Image => {
            let image = element.msg_mut("image");
            let drawing = image.msg_mut(drawing_name);
            drawing.set_msg("natural_size", natural);
            let bounds = drawing.msg_mut("custom_image_bounds");
            bounds.msg_mut("origin");
            bounds.msg_mut("size");
            drawing.msg_mut("crop_insets");
            drawing.set_enum("alpha_type", "ALPHA_TYPE_STRAIGHT");
            image.msg_mut("file").set_msg("local_url", local_url);
        }
        GraphicKind::Video => {
            let info = graphic.video.clone().unwrap_or(VideoInfo {
                duration: 0.0,
                frame_rate: 30.0,
                codec: "h264".into(),
            });
            let video = element.msg_mut("video");
            let drawing = video.msg_mut(drawing_name);
            drawing.set_msg("natural_size", natural);
            let bounds = drawing.msg_mut("custom_image_bounds");
            bounds.msg_mut("origin");
            bounds.msg_mut("size");
            drawing.msg_mut("crop_insets");
            drawing.set_enum("alpha_type", "ALPHA_TYPE_STRAIGHT");
            video.msg_mut("audio").set_f64("volume", 1.0);
            let transport = video.msg_mut("transport");
            transport.set_f64("play_rate", 1.0);
            transport.set_f64("out_point", info.duration);
            transport.set_f64("end_point", info.duration);
            transport.set_enum("retrigger", "RETRIGGER_SETTING_AUTOMATIC");
            let facts = video.msg_mut("video");
            facts.set_f64("frame_rate", info.frame_rate);
            facts.set_f64("thumbnail_position", -1.0);
            facts.set_f64("soft_loop_duration", 0.5);
            video.msg_mut("file").set_msg("local_url", local_url);
            element.msg_mut("metadata").set_str("format", &info.codec);
        }
    }
    element
}

/// One slide: ProPresenter's blank presentation-slide action, then the media action.
pub fn build_cue(staged: &StagedGraphic, platform: &str, uuids: &mut dyn UuidSource) -> Message {
    let graphic = &staged.graphic;
    let mut cue = Message::new_named("rv.data.Cue").expect("schema has Cue");
    set_uuid(&mut cue, &new_id(uuids));
    cue.set_str("name", &graphic.name);
    cue.msg_mut("hot_key");
    cue.set_bool("isEnabled", true);

    let mut slide = Message::new_named("rv.data.Action").expect("schema has Action");
    set_uuid(&mut slide, &new_id(uuids));
    slide.msg_mut("label").set_str("text", &graphic.name);
    slide.set_bool("isEnabled", true);
    slide.set_enum("type", "ACTION_TYPE_PRESENTATION_SLIDE");
    {
        let presentation = slide.msg_mut("slide").msg_mut("presentation");
        let base = presentation.msg_mut("base_slide");
        base.set_msg("size", size_message(1920.0, 1080.0));
        set_uuid(base, &new_id(uuids));
        presentation
            .msg_mut("chord_chart")
            .set_enum("platform", platform);
    }
    cue.push("actions", slide);

    let mut media = Message::new_named("rv.data.Action").expect("schema has Action");
    set_uuid(&mut media, &new_id(uuids));
    media.set_bool("isEnabled", true);
    media.set_enum("type", "ACTION_TYPE_MEDIA");
    if let (GraphicKind::Video, Some(info)) = (graphic.kind, &graphic.video) {
        media.set_f64("duration", info.duration);
    }
    let element = media_element(staged, platform, uuids);
    {
        let action = media.msg_mut("media");
        action.set_msg("element", element);
        action.msg_mut("audio");
    }
    cue.push("actions", media);
    cue
}

fn cue_group(cue_uuid: &str, uuids: &mut dyn UuidSource) -> Message {
    let mut group =
        Message::new_named("rv.data.Presentation.CueGroup").expect("schema has CueGroup");
    let inner = group.msg_mut("group");
    set_uuid(inner, &new_id(uuids));
    inner.msg_mut("hotKey");
    group.add("cue_identifiers").set_str("string", cue_uuid);
    group
}

/// Add the graphics' slides to a presentation that already holds the generated verse and point slides.
///
/// The cue groups from `first_generated_group` on are the ones the planner made, one for each verse or point, in order; `passages` says
/// which verse or point each is. Each graphic gets a group of its own so it stands alone in ProPresenter's slide list. Returns the new
/// cues' ids (so an undo takes them out again).
pub fn insert_graphics(
    presentation: &mut Message,
    graphics: &[StagedGraphic],
    first_generated_group: usize,
    passages: &[usize],
    uuids: &mut dyn UuidSource,
) -> Result<Vec<String>> {
    if graphics.is_empty() {
        return Ok(Vec::new());
    }
    let platform = platform_name(presentation);
    let existing: BTreeSet<String> = crate::writer::all_uuids(presentation).into_iter().collect();
    let total = presentation.len("cue_groups");
    let mut cue_ids = Vec::new();
    // (index of the group it goes in front of, the group), in drop order
    let mut placed: Vec<(usize, Message)> = Vec::new();
    for staged in graphics {
        let cue = build_cue(staged, &platform, uuids);
        if crate::writer::all_uuids(&cue)
            .iter()
            .any(|u| existing.contains(u))
        {
            return Err(PpError::value(
                "a new slide's id collides with the presentation",
            ));
        }
        let cue_id = uuid_of(&cue).to_string();
        let group = cue_group(&cue_id, uuids);
        presentation.push("cues", cue);
        cue_ids.push(cue_id);
        let before = match staged.anchor {
            Anchor::Start => first_generated_group,
            Anchor::End => total,
            Anchor::After(passage) => passages
                .iter()
                .rposition(|p| *p <= passage)
                .map(|i| first_generated_group + i + 1)
                .unwrap_or(first_generated_group),
        };
        placed.push((before.min(total), group));
    }
    let groups: Vec<Message> = presentation
        .msgs("cue_groups")
        .into_iter()
        .cloned()
        .collect();
    presentation.clear_list("cue_groups");
    for (index, group) in groups.into_iter().enumerate() {
        for (_, new_group) in placed.iter().filter(|(before, _)| *before == index) {
            presentation.push("cue_groups", new_group.clone());
        }
        presentation.push("cue_groups", group);
    }
    for (_, new_group) in placed.iter().filter(|(before, _)| *before == total) {
        presentation.push("cue_groups", new_group.clone());
    }
    Ok(cue_ids)
}

fn platform_name(presentation: &Message) -> String {
    let platform = presentation
        .msg("application_info")
        .map(|info| info.i32("platform"))
        .unwrap_or(1);
    if platform == 2 {
        "PLATFORM_WINDOWS".into()
    } else {
        "PLATFORM_MACOS".into()
    }
}

/// The graphics of one import, in the order they go in, each with the place it goes.
#[derive(Debug, Clone, Default)]
pub struct GraphicsJob {
    pub items: Vec<(Graphic, Anchor)>,
}

// ------------------------------------------------------------------------------------------------------------ copying the files

/// ProPresenter keeps the files its slides show in `Media/Assets`, beside `Libraries`.
pub fn media_assets_folder(transport: &dyn Transport) -> String {
    let library = transport.library_folder("x");
    let root = Path::new(&library)
        .parent()
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_default();
    root.join("Media")
        .join("Assets")
        .to_string_lossy()
        .into_owned()
}

/// A file name that is safe on macOS and Windows.
pub fn safe_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                '-'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned
        .trim_start_matches(|c: char| c == '.' || c.is_whitespace())
        .trim_end()
        .to_string();
    // Short enough for any file system (macOS allows 255 bytes), keeping the end of the name: its extension says what the file is.
    let (stem, ext) = match cleaned.rsplit_once('.') {
        Some((stem, ext)) if !ext.is_empty() && ext.len() <= 8 => {
            (stem.to_string(), format!(".{ext}"))
        }
        _ => (cleaned.clone(), String::new()),
    };
    let mut stem: String = stem.trim_end().to_string();
    while stem.len() + ext.len() > 200 {
        stem.pop();
    }
    let cleaned = format!("{stem}{ext}");
    let cleaned = if stem.is_empty() || !cleaned.contains('.') {
        "graphic".to_string() + &cleaned
    } else {
        cleaned
    };
    // Windows treats these names as devices, whatever the extension
    let stem = cleaned
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|c: char| c.is_ascii_digit() && c != '0'));
    if reserved {
        format!("_{cleaned}")
    } else {
        cleaned
    }
}

/// Copy every graphic into `Media/Assets` and say where each landed. A file that is already there with the same bytes is reused; a different
/// file with the same name gets a number (`Photo 2.jpg`); nothing is ever overwritten.
pub fn stage_graphics(
    transport: &dyn Transport,
    items: &[(Graphic, Anchor)],
    work: &Path,
) -> VvResult<Vec<StagedGraphic>> {
    let folder = media_assets_folder(transport);
    fs::create_dir_all(&folder)
        .map_err(|e| VvError::write(format!("Could not open the media folder {folder}: {e}")))?;
    let mut taken: BTreeSet<String> = BTreeSet::new();
    let mut out: Vec<StagedGraphic> = Vec::new();
    for (graphic, anchor) in items {
        let wanted = safe_file_name(&graphic.name);
        let (stem, ext) = match wanted.rsplit_once('.') {
            Some((s, e)) => (s.to_string(), format!(".{e}")),
            None => (wanted.clone(), String::new()),
        };
        let mut number = 1usize;
        let (stored, created) = loop {
            let candidate = if number == 1 {
                wanted.clone()
            } else {
                format!("{stem} {number}{ext}")
            };
            number += 1;
            if number > 500 {
                return Err(VvError::write(format!(
                    "Could not find a free name for {wanted} in the media folder"
                )));
            }
            let key = candidate.to_lowercase();
            if taken.contains(&key) {
                continue;
            }
            let path = Path::new(&folder).join(&candidate);
            if path.exists() {
                match sha256_file(&path) {
                    Ok(sha) if sha == graphic.sha256 => break (candidate, false),
                    _ => continue,
                }
            }
            let temp = work.join(format!("graphic-{}", graphic.id));
            fs::write(&temp, graphic.bytes.as_slice())?;
            transport.create_file(&temp, &path.to_string_lossy())?;
            let _ = fs::remove_file(&temp);
            break (candidate, true);
        };
        taken.insert(stored.to_lowercase());
        let absolute_path = Path::new(&folder)
            .join(&stored)
            .to_string_lossy()
            .into_owned();
        out.push(StagedGraphic {
            graphic: graphic.clone(),
            anchor: *anchor,
            relative_path: format!("Media/Assets/{stored}"),
            absolute_path,
            stored_name: stored,
            created,
        });
    }
    Ok(out)
}

/// Take the copies an import made back out of the media folder: only the ones it created, only while the bytes are still the ones it wrote,
/// and not when a later import that is still active shows the same file.
pub fn remove_staged(
    transport: &dyn Transport,
    created: &[(String, String)],
    still_used: &BTreeSet<String>,
) -> Vec<String> {
    let mut notes = Vec::new();
    for (path, sha) in created {
        if still_used.contains(path) {
            notes.push(format!("kept {path}: a later import uses it"));
            continue;
        }
        match transport.delete_file(path, sha) {
            Ok(_) => notes.push(format!("removed {path}")),
            Err(e) => notes.push(format!("left {path} in place: {}", e.message)),
        }
    }
    notes
}

// ------------------------------------------------------------------------------------------------------------ guessing the place

/// Where VerseVision thinks a graphic goes, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub graphic: usize,
    pub anchor: Anchor,
    pub reason: String,
    /// True when it is a guess from the name or from where the notes talk about it; false for "no match, so at the end".
    pub matched: bool,
}

const FILLER: [&str; 24] = [
    "img",
    "image",
    "photo",
    "picture",
    "pic",
    "screenshot",
    "screen",
    "shot",
    "slide",
    "final",
    "copy",
    "new",
    "scan",
    "the",
    "and",
    "of",
    "for",
    "to",
    "a",
    "an",
    "in",
    "on",
    "jpg",
    "png",
];

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn name_words(file: &str) -> Vec<String> {
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    // Camera numbers (IMG_20261207, DSC0412) say nothing about the notes.
    words(stem)
        .into_iter()
        .filter(|w| !FILLER.contains(&w.as_str()))
        .filter(|w| !(w.len() >= 4 && w.chars().all(|c| c.is_ascii_digit())))
        .collect()
}

/// For each graphic, the place in the generated slides it most likely belongs. Only the names are read (never the pictures); a name that
/// says "point 3", "intro" or "closing", or that shares its words with a verse or point of the notes, gets a place and a reason, and
/// anything else goes to the end. Every suggestion is shown in the review for the person to change.
pub fn suggest_anchors(result: &NotesImportResult, graphics: &[Graphic]) -> Vec<Suggestion> {
    let slides = &result.slide_plan.slides;
    // (decision id, kind, passage index of its last slide, words, label)
    let mut places: Vec<(DecisionKind, usize, Vec<String>, String)> = Vec::new();
    for d in &result.decisions {
        if d.slide_count == 0 || !matches!(d.kind, DecisionKind::Verse | DecisionKind::Point) {
            continue;
        }
        let last = d.first_slide + d.slide_count - 1;
        let Some(slide) = slides.get(last) else {
            continue;
        };
        let mut text = d.title.clone();
        for s in &slides[d.first_slide..=last] {
            text.push(' ');
            text.push_str(&s.reference_text);
            text.push(' ');
            text.push_str(&s.body_text);
        }
        let label = if d.title.is_empty() {
            d.text.chars().take(40).collect()
        } else {
            d.title.chars().take(40).collect()
        };
        places.push((d.kind, slide.source_passage_index, words(&text), label));
    }
    let point_places: Vec<&(DecisionKind, usize, Vec<String>, String)> = places
        .iter()
        .filter(|p| p.0 == DecisionKind::Point)
        .collect();
    let number_hint = regex::Regex::new(r"(?i)\bpoints?[ _-]*(\d+)\b").expect("pattern");
    graphics
        .iter()
        .map(|g| {
            let lower = g.name.to_lowercase();
            let wordset = words(&lower);
            let end = Suggestion {
                graphic: g.id,
                anchor: Anchor::End,
                reason: "No match in the notes: placed at the end".into(),
                matched: false,
            };
            if let Some(n) = number_hint
                .captures(&lower)
                .and_then(|c| c[1].parse::<usize>().ok())
            {
                return match point_places.get(n.wrapping_sub(1)) {
                    Some(p) if n >= 1 => Suggestion {
                        graphic: g.id,
                        anchor: Anchor::After(p.1),
                        reason: format!("Its name says point {n}: after \u{201c}{}\u{201d}", p.3),
                        matched: true,
                    },
                    _ => Suggestion {
                        reason: format!("Its name says point {n} but the notes have fewer points: placed at the end"),
                        ..end
                    },
                };
            }
            if wordset.iter().any(|w| ["intro", "introduction", "opening", "title", "welcome"].contains(&w.as_str())) {
                return Suggestion {
                    graphic: g.id,
                    anchor: Anchor::Start,
                    reason: "Its name says it opens the message: placed at the start".into(),
                    matched: true,
                };
            }
            if wordset.iter().any(|w| ["closing", "conclusion", "outro", "end", "ending", "invitation"].contains(&w.as_str())) {
                return Suggestion {
                    graphic: g.id,
                    anchor: Anchor::End,
                    reason: "Its name says it closes the message: placed at the end".into(),
                    matched: true,
                };
            }
            let mine = name_words(&g.name);
            if mine.is_empty() {
                return end;
            }
            let mut best: Option<(f64, usize, usize, &str)> = None; // score, hits, passage, label
            let mut ties = 0usize;
            for (_, passage, theirs, label) in &places {
                let matched: Vec<&String> = mine.iter().filter(|w| theirs.contains(*w)).collect();
                let strong = matched.iter().any(|w| w.len() >= 4);
                if !strong {
                    continue;
                }
                let score = matched.len() as f64 / mine.len() as f64;
                if score < 0.5 {
                    continue;
                }
                match best {
                    Some((b, ..)) if score < b => {}
                    Some((b, ..)) if (score - b).abs() < f64::EPSILON => ties += 1,
                    _ => {
                        best = Some((score, matched.len(), *passage, label.as_str()));
                        ties = 0;
                    }
                }
            }
            match best {
                Some((_, _, passage, label)) => Suggestion {
                    graphic: g.id,
                    anchor: Anchor::After(passage),
                    reason: if ties == 0 {
                        format!("Its name matches \u{201c}{label}\u{201d} in the notes: placed after it")
                    } else {
                        format!(
                            "Its name matches \u{201c}{label}\u{201d} and {} in the notes; the first is used",
                            if ties == 1 { "1 other place".to_string() } else { format!("{ties} other places") }
                        )
                    },
                    matched: true,
                },
                None => end,
            }
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------------------ remembering what an import copied

/// What an import put in the media folder, kept beside the history so an undo can take the copies out again.
fn ledger_load(path: &Path) -> serde_json::Map<String, serde_json::Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default()
}

fn ledger_save(
    path: &Path,
    ledger: &serde_json::Map<String, serde_json::Value>,
) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(&serde_json::Value::Object(ledger.clone()))
        .map_err(std::io::Error::other)?;
    let temp = path.with_extension("tmp");
    fs::write(&temp, text)?;
    fs::rename(&temp, path)
}

/// Remember the copies of an import (`created` says which ones this import made).
pub fn ledger_record(path: &Path, import_id: &str, staged: &[StagedGraphic]) {
    let mut ledger = ledger_load(path);
    let rows: Vec<serde_json::Value> = staged
        .iter()
        .map(|s| {
            serde_json::json!({
                "path": s.absolute_path, "sha256": s.graphic.sha256, "created": s.created,
            })
        })
        .collect();
    ledger.insert(import_id.to_string(), serde_json::Value::Array(rows));
    let _ = ledger_save(path, &ledger);
}

/// Take back the copies an import made: forget the import, and remove each file it created unless a later import still shows it.
pub fn ledger_release(path: &Path, transport: &dyn Transport, import_id: &str) -> Vec<String> {
    let mut ledger = ledger_load(path);
    let Some(rows) = ledger.remove(import_id) else {
        return Vec::new();
    };
    let rows = rows.as_array().cloned().unwrap_or_default();
    let in_use: BTreeSet<String> = ledger
        .values()
        .filter_map(|v| v.as_array())
        .flatten()
        .filter_map(|row| row["path"].as_str().map(str::to_string))
        .collect();
    let created: Vec<(String, String)> = rows
        .iter()
        .filter(|row| row["created"].as_bool() == Some(true))
        .filter_map(|row| {
            Some((
                row["path"].as_str()?.to_string(),
                row["sha256"].as_str()?.to_string(),
            ))
        })
        .collect();
    let notes = remove_staged(transport, &created, &in_use);
    // A copy that stays because a later import shows it now belongs to that import: its undo takes it out.
    let handed_on: BTreeSet<&str> = created
        .iter()
        .map(|(p, _)| p.as_str())
        .filter(|p| in_use.contains(*p))
        .collect();
    let mut taken_over: BTreeSet<String> = BTreeSet::new();
    for rows in ledger.values_mut().filter_map(|v| v.as_array_mut()) {
        for row in rows.iter_mut() {
            let Some(file) = row["path"].as_str().map(str::to_string) else {
                continue;
            };
            if handed_on.contains(file.as_str()) && taken_over.insert(file) {
                row["created"] = serde_json::Value::Bool(true);
            }
        }
    }
    let _ = ledger_save(path, &ledger);
    notes
}

/// Where the ledger of an import's copies lives, next to the history.
pub fn ledger_path(history_path: &Path) -> std::path::PathBuf {
    history_path.with_file_name("graphics-media.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(width.to_be_bytes());
        b.extend(height.to_be_bytes());
        b.extend([8, 6, 0, 0, 0, 0, 0, 0, 0]);
        b.extend(b"\0\0\0\0IEND\xaeB`\x82");
        b
    }

    fn graphic(id: usize, name: &str) -> Graphic {
        Graphic::read(id, name, GraphicKind::Image, png(1920, 1080)).unwrap()
    }

    #[test]
    fn reads_the_size_of_each_picture_type() {
        assert_eq!(image_size(&png(640, 480)), Some((640, 480)));
        assert_eq!(image_size(b"GIF89a\x40\x01\xf0\x00"), Some((320, 240)));
        // a finished file ends the way its format ends; a download that stopped half way does not
        assert!(image_is_whole(&png(10, 10)));
        assert!(!image_is_whole(&png(10, 10)[..32]));
        // a JPEG: segments, then the scan data, then the end marker; a picture with a movie after it is whole, a cut one is not
        let jpeg = |scan: &[u8], tail: &[u8]| {
            let mut j = b"\xff\xd8\xff\xe0\x00\x06abcd\xff\xda\x00\x04xx".to_vec();
            j.extend(scan);
            j.extend(tail);
            j
        };
        assert!(image_is_whole(&jpeg(
            b"\x12\xff\x00\x34\xff\xd0\x56",
            b"\xff\xd9"
        )));
        assert!(image_is_whole(&jpeg(
            b"\x12",
            b"\xff\xd9and then a whole movie"
        )));
        assert!(!image_is_whole(&jpeg(b"\x12\xff\x00\x34", b"")));
        assert!(!image_is_whole(&jpeg(b"\x12\xff", b"")));
        assert!(!image_is_whole(b"\xff\xd8\xff\xc0\x00\x11"));
        assert!(!image_is_whole(b"\xff\xd8"));
        assert!(image_is_whole(b"GIF89a....;\0\0"));
        assert!(!image_is_whole(b"GIF89a...."));
        assert!(image_is_whole(b"BM anything"));
        let mut bmp = vec![0u8; 26];
        bmp[0] = b'B';
        bmp[1] = b'M';
        bmp[18..22].copy_from_slice(&800i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&(-600i32).to_le_bytes());
        assert_eq!(image_size(&bmp), Some((800, 600)));
        // a JPEG: SOI, an APP0 segment, then SOF0 with height 300 and width 500
        let jpeg = [
            0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x04, 0x00, 0x00, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01,
            0x2C, 0x01, 0xF4, 0x03,
        ];
        assert_eq!(image_size(&jpeg), Some((500, 300)));
        // a little-endian TIFF with width and height in its first directory
        let mut tiff = b"II*\0\x08\0\0\0\x02\0".to_vec();
        tiff.extend([0x00, 0x01, 0x03, 0x00, 1, 0, 0, 0, 0x00, 0x04, 0, 0]);
        tiff.extend([0x01, 0x01, 0x03, 0x00, 1, 0, 0, 0, 0x00, 0x03, 0, 0]);
        assert_eq!(image_size(&tiff), Some((1024, 768)));
        assert_eq!(image_size(b"not a picture at all"), None);
        assert_eq!(image_size(&png(0, 10)), None);
    }

    #[test]
    fn a_picture_with_the_wrong_name_is_refused_by_what_it_holds() {
        let error = Graphic::read(
            0,
            "a/b/fake.png",
            GraphicKind::Image,
            b"<html></html>".to_vec(),
        )
        .unwrap_err();
        assert!(error.contains("fake.png"), "{error}");
        let g = Graphic::read(3, "folder/Photo One.PNG", GraphicKind::Image, png(10, 20)).unwrap();
        assert_eq!(
            (g.name.as_str(), g.format().as_str(), g.width, g.height),
            ("Photo One.PNG", "PNG", 10, 20)
        );
    }

    fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend(kind);
        out.extend(body);
        out
    }

    fn mp4() -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&1000u32.to_be_bytes());
        mvhd[16..20].copy_from_slice(&10_000u32.to_be_bytes()); // 10 s
        let mut tkhd = vec![0u8; 84];
        tkhd[76..80].copy_from_slice(&(1280u32 << 16).to_be_bytes());
        tkhd[80..84].copy_from_slice(&(720u32 << 16).to_be_bytes());
        let mut hdlr = vec![0u8; 12];
        hdlr[8..12].copy_from_slice(b"vide");
        let mut stsd = vec![0u8; 8];
        stsd.extend(atom(b"avc1", &[0u8; 8]));
        let mut stts = vec![0u8; 4];
        stts.extend(1u32.to_be_bytes());
        stts.extend(300u32.to_be_bytes()); // 300 frames in 10 s = 30 fps
        stts.extend(1u32.to_be_bytes());
        let stbl = [atom(b"stsd", &stsd), atom(b"stts", &stts)].concat();
        let minf = atom(b"stbl", &stbl);
        let mdia = [atom(b"hdlr", &hdlr), atom(b"minf", &minf)].concat();
        let trak = [atom(b"tkhd", &tkhd), atom(b"mdia", &mdia)].concat();
        let moov = [atom(b"mvhd", &mvhd), atom(b"trak", &trak)].concat();
        [atom(b"ftyp", b"isom\0\0\0\0"), atom(b"moov", &moov)].concat()
    }

    #[test]
    fn reads_a_video_s_size_length_rate_and_codec() {
        let (w, h, info) = video_info(&mp4()).unwrap();
        assert_eq!((w, h), (1280, 720));
        assert!((info.duration - 10.0).abs() < 1e-9);
        assert!((info.frame_rate - 30.0).abs() < 1e-9);
        assert_eq!(info.codec, "h264");
        assert!(video_info(b"just some bytes here").is_none());
    }

    fn sequential_ids() -> impl FnMut() -> String {
        let mut n = 0u32;
        move || {
            n += 1;
            format!("00000000-0000-0000-0000-{n:012}")
        }
    }

    fn staged(name: &str, anchor: Anchor) -> StagedGraphic {
        StagedGraphic {
            graphic: graphic(0, name),
            anchor,
            relative_path: format!("Media/Assets/{name}"),
            absolute_path: format!("/Users/me/Documents/ProPresenter/Media/Assets/{name}"),
            stored_name: name.to_string(),
            created: true,
        }
    }

    #[test]
    fn a_picture_slide_has_the_shape_propresenter_writes() {
        let mut ids = sequential_ids();
        let cue = build_cue(
            &staged("Green Orange.png", Anchor::End),
            "PLATFORM_MACOS",
            &mut ids,
        );
        assert_eq!(cue.str("name"), "Green Orange.png");
        let actions = cue.msgs("actions");
        assert_eq!(actions.len(), 2);
        // a blank slide first, then the media
        assert_eq!(actions[0].i32("type"), 11);
        assert_eq!(actions[1].i32("type"), 2);
        let media = actions[1].msg("media").unwrap();
        assert!(
            media.has("audio"),
            "ProPresenter writes an empty audio message beside the element"
        );
        let element = media.msg("element").unwrap();
        assert_eq!(element.msg("metadata").unwrap().str("format"), "png");
        let url = element.msg("url").unwrap();
        assert_eq!(
            url.str("absolute_string"),
            "file:///Users/me/Documents/ProPresenter/Media/Assets/Green%20Orange.png"
        );
        assert_eq!(
            url.msg("local").unwrap().str("path"),
            "Media/Assets/Green Orange.png"
        );
        let drawing = element.msg("image").unwrap().msg("drawing").unwrap();
        let size = drawing.msg("natural_size").unwrap();
        assert_eq!(
            (size.float("width"), size.float("height")),
            (1920.0, 1080.0)
        );
        // every id is new and unique
        let ids = crate::writer::all_uuids(&cue);
        let unique: BTreeSet<&String> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn a_video_slide_carries_the_length_and_frame_rate() {
        let (w, h, info) = video_info(&mp4()).unwrap();
        let mut video = Graphic::read(0, "Clip.mp4", GraphicKind::Video, mp4()).unwrap();
        assert_eq!((video.width, video.height), (w, h));
        video.video = Some(info);
        let staged = StagedGraphic {
            graphic: video,
            ..staged("Clip.mp4", Anchor::End)
        };
        let mut ids = sequential_ids();
        let cue = build_cue(&staged, "PLATFORM_MACOS", &mut ids);
        let media_action = cue.msgs("actions")[1];
        assert!((media_action.float("duration") - 10.0).abs() < 1e-9);
        let element = media_action.msg("media").unwrap().msg("element").unwrap();
        assert_eq!(element.msg("metadata").unwrap().str("format"), "h264");
        let video = element.msg("video").unwrap();
        assert!((video.msg("video").unwrap().float("frame_rate") - 30.0).abs() < 1e-9);
        assert!((video.msg("transport").unwrap().float("out_point") - 10.0).abs() < 1e-9);
    }

    #[test]
    fn file_names_and_urls_are_safe() {
        assert_eq!(safe_file_name("a:b/c*d.png"), "a-b-c-d.png");
        assert_eq!(safe_file_name("  .hidden.png"), "hidden.png");
        assert_eq!(safe_file_name("noext"), "graphicnoext");
        let long = safe_file_name(&format!("{}.png", "x".repeat(400)));
        assert!(
            long.ends_with(".png") && long.len() <= 200,
            "{}",
            long.len()
        );
        let cjk = safe_file_name(&format!("{}.jpg", "日".repeat(300)));
        assert!(
            cjk.ends_with(".jpg") && cjk.len() <= 200 && cjk.is_char_boundary(cjk.len()),
            "{}",
            cjk.len()
        );
        assert_eq!(safe_file_name("con.png"), "_con.png");
        assert_eq!(safe_file_name("LPT3.jpg"), "_LPT3.jpg");
        assert_eq!(safe_file_name("console.png"), "console.png");
        assert_eq!(
            file_url("/Users/me/Documents/ProPresenter/Media/Assets/Light of the World.jpg"),
            "file:///Users/me/Documents/ProPresenter/Media/Assets/Light%20of%20the%20World.jpg"
        );
        assert_eq!(
            file_url("C:\\Users\\me\\a b.png"),
            "file:///C:/Users/me/a%20b.png"
        );
    }
}
