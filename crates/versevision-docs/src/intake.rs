//! What was dropped on the page: sort every file into a notes document, a graphic ProPresenter can show, a file that is ignored
//! on purpose (`.DS_Store`, `__MACOSX/`...) or one VerseVision cannot use (with the reason). Zip files are opened and folders keep their
//! order, so a person can drop notes and pictures one by one, in a folder or in a zip.

use std::io::{Cursor, Read};

/// The largest graphic VerseVision takes (a picture or a short video).
pub const MAX_GRAPHIC_BYTES: usize = 512 * 1024 * 1024;
/// The most VerseVision takes in one drop, all files together.
pub const MAX_BATCH_BYTES: usize = 1024 * 1024 * 1024;
/// The most files one drop (zip files opened) may hold.
pub const MAX_FILES: usize = 400;
/// How deep zip files inside zip files are opened.
const MAX_ZIP_DEPTH: usize = 2;

const IMAGES: [&str; 7] = [".png", ".jpg", ".jpeg", ".gif", ".bmp", ".tif", ".tiff"];
const VIDEOS: [&str; 3] = [".mp4", ".mov", ".m4v"];

/// What a file is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadKind {
    /// Sermon notes: the existing flow reads these.
    Document,
    Image,
    Video,
    /// A zip file: its files are sorted one by one.
    Archive,
    /// Computer clutter that nobody meant to drop (not worth a warning).
    Ignored,
    Unsupported,
}

/// One dropped file: the path the browser or the zip gave it (folders keep their `a/b.png` shape) and its bytes.
#[derive(Debug, Clone)]
pub struct Upload {
    pub path: String,
    pub bytes: Vec<u8>,
}

impl Upload {
    /// The file name without its folders.
    pub fn name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// A file that was left out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub name: String,
    pub reason: String,
}

/// Everything that was dropped, sorted.
#[derive(Debug, Clone, Default)]
pub struct Intake {
    pub documents: Vec<Upload>,
    pub images: Vec<Upload>,
    pub videos: Vec<Upload>,
    pub skipped: Vec<Skipped>,
}

impl Intake {
    /// Pictures and videos in show order (natural order of their paths).
    pub fn graphics(&self) -> Vec<&Upload> {
        let mut all: Vec<&Upload> = self.images.iter().chain(self.videos.iter()).collect();
        all.sort_by(|a, b| natural_cmp(&a.path, &b.path));
        all
    }
}

/// `\` becomes `/`, empty and `.` parts and a leading `/` go, `..` parts are refused (a zip entry must stay inside its zip).
pub fn clean_path(raw: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in raw.split(['/', '\\']) {
        match part {
            "" | "." => {}
            ".." => return None,
            p => parts.push(p),
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn suffix(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    match base.rfind('.') {
        Some(i) if i > 0 && i < base.len() - 1 => base[i..].to_lowercase(),
        _ => String::new(),
    }
}

/// True for clutter that file managers add and nobody dropped on purpose.
fn is_clutter(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.split('/').any(|part| part == "__macosx")
        || lower.rsplit('/').next().is_some_and(|base| {
            base.starts_with('.') || base == "thumbs.db" || base == "desktop.ini"
        })
}

/// Sort one name.
pub fn kind_of(path: &str) -> UploadKind {
    if is_clutter(path) {
        return UploadKind::Ignored;
    }
    let ext = suffix(path);
    if crate::ALLOWED_SUFFIXES.contains(&ext.as_str()) {
        UploadKind::Document
    } else if IMAGES.contains(&ext.as_str()) {
        UploadKind::Image
    } else if VIDEOS.contains(&ext.as_str()) {
        UploadKind::Video
    } else if ext == ".zip" {
        UploadKind::Archive
    } else {
        UploadKind::Unsupported
    }
}

/// Why a file cannot be used, in words for the page.
pub fn unsupported_reason(path: &str) -> String {
    let ext = suffix(path);
    match ext.as_str() {
        ".webp" | ".heic" | ".heif" | ".svg" | ".avif" => format!(
            "ProPresenter does not take {ext} pictures from VerseVision; save it as PNG or JPEG first"
        ),
        ".mp3" | ".wav" | ".m4a" | ".aac" | ".aif" | ".aiff" | ".flac" => {
            "Audio files are not imported yet".to_string()
        }
        ".avi" | ".mkv" | ".wmv" | ".webm" | ".flv" | ".mpg" | ".mpeg" => format!(
            "ProPresenter does not play {ext} video; convert it to MP4 or MOV first"
        ),
        ".pptx" | ".ppt" | ".key" | ".pages" | ".rtf" | ".odt" => format!(
            "{ext} files are not read; save the notes as PDF, Word, text, Markdown or HTML"
        ),
        "" => "It has no file type".to_string(),
        other => format!("{other} files are not something VerseVision can import"),
    }
}

/// Natural order: `slide2` before `slide10`, case ignored, folders first by their names.
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut left = String::new();
                while let Some(&c) = x.peek().filter(|c| c.is_ascii_digit()) {
                    left.push(c);
                    x.next();
                }
                let mut right = String::new();
                while let Some(&d) = y.peek().filter(|d| d.is_ascii_digit()) {
                    right.push(d);
                    y.next();
                }
                let (left, right) = (left.trim_start_matches('0'), right.trim_start_matches('0'));
                let order = left.len().cmp(&right.len()).then_with(|| left.cmp(right));
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Sort the dropped files. Zip files are opened (up to two levels deep); anything unusable is reported in `skipped`, never silently lost.
pub fn sort_uploads(uploads: Vec<Upload>) -> Intake {
    let mut intake = Intake::default();
    let mut budget = Budget { files: 0, bytes: 0 };
    for upload in uploads {
        place(upload, 0, &mut budget, &mut intake);
    }
    intake
}

struct Budget {
    files: usize,
    bytes: usize,
}

fn skip(intake: &mut Intake, path: &str, reason: impl Into<String>) {
    intake.skipped.push(Skipped {
        name: path.to_string(),
        reason: reason.into(),
    });
}

fn place(mut upload: Upload, depth: usize, budget: &mut Budget, intake: &mut Intake) {
    let Some(path) = clean_path(&upload.path) else {
        skip(intake, &upload.path, "The file name is not safe to use");
        return;
    };
    upload.path = path;
    let kind = kind_of(&upload.path);
    if kind == UploadKind::Ignored {
        return;
    }
    if budget.files >= MAX_FILES {
        skip(
            intake,
            &upload.path,
            format!("Only {MAX_FILES} files can be imported at once"),
        );
        return;
    }
    let too_big = match kind {
        UploadKind::Document => upload.bytes.len() > crate::MAX_UPLOAD_BYTES,
        _ => upload.bytes.len() > MAX_GRAPHIC_BYTES,
    };
    if too_big {
        let limit = if kind == UploadKind::Document {
            "25 MB"
        } else {
            "512 MB"
        };
        skip(
            intake,
            &upload.path,
            format!("It is too large (limit {limit})"),
        );
        return;
    }
    if budget.bytes + upload.bytes.len() > MAX_BATCH_BYTES {
        skip(
            intake,
            &upload.path,
            "The drop is over 1 GB in total; drop the rest again afterwards",
        );
        return;
    }
    if upload.bytes.is_empty() {
        skip(intake, &upload.path, "The file is empty");
        return;
    }
    match kind {
        UploadKind::Ignored => {}
        UploadKind::Unsupported => {
            let reason = unsupported_reason(&upload.path);
            skip(intake, &upload.path, reason);
        }
        UploadKind::Archive => open_zip(upload, depth, budget, intake),
        UploadKind::Document => {
            budget.files += 1;
            budget.bytes += upload.bytes.len();
            intake.documents.push(upload);
        }
        UploadKind::Image => {
            budget.files += 1;
            budget.bytes += upload.bytes.len();
            intake.images.push(upload);
        }
        UploadKind::Video => {
            budget.files += 1;
            budget.bytes += upload.bytes.len();
            intake.videos.push(upload);
        }
    }
}

fn open_zip(upload: Upload, depth: usize, budget: &mut Budget, intake: &mut Intake) {
    if depth >= MAX_ZIP_DEPTH {
        skip(
            intake,
            &upload.path,
            "A zip file inside a zip file inside a zip file is not opened",
        );
        return;
    }
    let mut archive = match zip::ZipArchive::new(Cursor::new(upload.bytes.as_slice())) {
        Ok(archive) => archive,
        Err(_) => {
            skip(intake, &upload.path, "The zip file could not be opened");
            return;
        }
    };
    // Entries are read in the zip's own order, then sorted again by the caller where order matters.
    let folder = upload
        .path
        .rsplit_once('/')
        .map(|(f, _)| format!("{f}/"))
        .unwrap_or_default();
    let stem = upload
        .name()
        .rsplit_once('.')
        .map(|(s, _)| s.to_string())
        .unwrap_or_else(|| upload.name().to_string());
    let mut opened = 0usize;
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            skip(intake, &upload.path, "A file in the zip could not be read");
            continue;
        };
        if entry.is_dir() {
            continue;
        }
        if entry.encrypted() {
            skip(
                intake,
                &format!("{}/{}", upload.path, entry.name()),
                "The zip file is password protected",
            );
            continue;
        }
        let inner = entry.name().to_string();
        let Some(inner_clean) = clean_path(&inner) else {
            skip(
                intake,
                &format!("{}/{}", upload.path, inner),
                "The file name is not safe to use",
            );
            continue;
        };
        if kind_of(&inner_clean) == UploadKind::Ignored {
            continue;
        }
        // Never trust the size in the zip header: stop reading past the limit.
        let limit = (MAX_GRAPHIC_BYTES as u64) + 1;
        let mut bytes = Vec::new();
        if entry.take(limit).read_to_end(&mut bytes).is_err() {
            skip(
                intake,
                &format!("{}/{}", upload.path, inner_clean),
                "The file could not be read from the zip",
            );
            continue;
        }
        opened += 1;
        // A zip's files live under the zip's own name, so two zips never mix their files.
        let path = format!("{folder}{stem}/{inner_clean}");
        place(Upload { path, bytes }, depth + 1, budget, intake);
    }
    if opened == 0 {
        skip(intake, &upload.path, "The zip file holds no files");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut out);
            let options = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            for (name, data) in files {
                writer.start_file(*name, options).unwrap();
                writer.write_all(data).unwrap();
            }
            writer.finish().unwrap();
        }
        out.into_inner()
    }

    fn up(path: &str, bytes: &[u8]) -> Upload {
        Upload {
            path: path.into(),
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn sorts_notes_pictures_videos_and_leftovers() {
        let intake = sort_uploads(vec![
            up("notes.pdf", b"x"),
            up("pics/one.PNG", b"x"),
            up("pics/two.jpeg", b"x"),
            up("clip.mov", b"x"),
            up("pics/.DS_Store", b"x"),
            up("__MACOSX/pics/._one.png", b"x"),
            up("logo.webp", b"x"),
            up("song.mp3", b"x"),
            up("slides.pptx", b"x"),
        ]);
        assert_eq!(intake.documents.len(), 1);
        assert_eq!(intake.images.len(), 2);
        assert_eq!(intake.videos.len(), 1);
        let skipped: Vec<_> = intake.skipped.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(skipped, ["logo.webp", "song.mp3", "slides.pptx"]);
        assert!(intake.skipped[0].reason.contains("PNG or JPEG"));
    }

    #[test]
    fn natural_order_counts_numbers_as_numbers() {
        let mut names = vec!["img10.png", "Img2.png", "img1.png", "a/img3.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(names, ["a/img3.png", "img1.png", "Img2.png", "img10.png"]);
        assert_eq!(natural_cmp("01 a", "1 a"), std::cmp::Ordering::Equal);
    }

    #[test]
    fn zip_files_are_opened_under_their_own_name() {
        let inner = zip_of(&[("deep.png", b"png")]);
        let outer = zip_of(&[
            ("sermon/notes.txt", b"Romans 8:1"),
            ("sermon/01 portrait.jpg", b"jpg"),
            ("sermon/__MACOSX/._x.jpg", b"junk"),
            ("sermon/", b""),
            ("nested.zip", &inner),
        ]);
        let intake = sort_uploads(vec![up("Sunday/Pack.zip", &outer)]);
        assert_eq!(intake.documents[0].path, "Sunday/Pack/sermon/notes.txt");
        let graphics: Vec<_> = intake.graphics().iter().map(|g| g.path.clone()).collect();
        assert_eq!(
            graphics,
            [
                "Sunday/Pack/nested/deep.png",
                "Sunday/Pack/sermon/01 portrait.jpg"
            ]
        );
        assert!(intake.skipped.is_empty(), "{:?}", intake.skipped);
    }

    #[test]
    fn zip_slip_names_and_endless_nesting_are_refused() {
        let evil = zip_of(&[("../outside.png", b"x"), ("ok.png", b"x")]);
        let intake = sort_uploads(vec![up("evil.zip", &evil)]);
        assert_eq!(intake.images.len(), 1);
        assert_eq!(intake.skipped.len(), 1);
        assert!(intake.skipped[0].reason.contains("not safe"));

        let level3 = zip_of(&[("x.png", b"x")]);
        let level2 = zip_of(&[("l3.zip", &level3)]);
        let level1 = zip_of(&[("l2.zip", &level2)]);
        let intake = sort_uploads(vec![up("l1.zip", &level1)]);
        assert!(intake.images.is_empty());
        assert!(intake.skipped[0].reason.contains("zip file inside a zip"));
    }

    #[test]
    fn empty_and_unreadable_files_are_reported() {
        let intake = sort_uploads(vec![
            up("blank.png", b""),
            up("broken.zip", b"not a zip"),
            up("empty.zip", &zip_of(&[])),
            up("README", b"x"),
        ]);
        let reasons: Vec<_> = intake.skipped.iter().map(|s| s.reason.as_str()).collect();
        assert_eq!(reasons.len(), 4, "{reasons:?}");
        assert!(reasons[0].contains("empty"));
        assert!(reasons[1].contains("could not be opened"));
    }

    #[test]
    fn clean_path_keeps_folders_and_refuses_parent_parts() {
        assert_eq!(clean_path("a\\b//c.png").as_deref(), Some("a/b/c.png"));
        assert_eq!(clean_path("/abs/x.png").as_deref(), Some("abs/x.png"));
        assert_eq!(clean_path("a/../b.png"), None);
        assert_eq!(clean_path("//"), None);
    }

    #[test]
    fn any_name_sorts_without_panicking_and_never_escapes() {
        let alphabet: Vec<char> = "ab.zZ/\\ _-日é✝\n\0..png.mov.zip.txt".chars().collect();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut uploads = Vec::new();
        for _ in 0..3000 {
            let n = (next() % 30) as usize;
            let name: String = (0..n)
                .map(|_| alphabet[(next() % alphabet.len() as u64) as usize])
                .collect();
            if let Some(clean) = clean_path(&name) {
                assert!(
                    !clean.split('/').any(|p| p == ".." || p.is_empty()),
                    "{name:?} -> {clean:?}"
                );
                assert!(
                    !clean.contains('\\') && !clean.starts_with('/'),
                    "{name:?} -> {clean:?}"
                );
            }
            let _ = kind_of(&name);
            let _ = natural_cmp(&name, &name.to_uppercase());
            uploads.push(up(&name, b"x"));
        }
        let sorted = sort_uploads(uploads);
        for u in sorted
            .documents
            .iter()
            .chain(&sorted.images)
            .chain(&sorted.videos)
        {
            assert!(
                !u.path.split('/').any(|p| p == ".." || p.is_empty()),
                "{:?}",
                u.path
            );
        }
    }
}
