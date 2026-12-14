//! Look up a quotation in locally installed ProPresenter Bibles. Never send the
//! quotation to a service, copy a Bible archive, or persist an index of its text.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use quick_xml::events::Event;
use quick_xml::Reader;
use versevision_core::references::{
    book_by_id, format_reference, verse_counts, PassageReference, VersePoint, VerseSpan,
};
use versevision_core::versions::canonical_version;
use zip::ZipArchive;

const MIN_WORDS: usize = 8;
const MAX_WORDS: usize = 160;
const MAX_ENTRY_BYTES: u64 = 4 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct WordingLookup(OnceLock<Vec<BookText>>);

struct BookText {
    id: String,
    version: Option<String>,
    verses: BTreeMap<VersePoint, String>,
}

impl WordingLookup {
    pub(crate) fn find(&self, text: &str) -> Vec<PassageReference> {
        let quote = normalize(text);
        if !(MIN_WORDS..=MAX_WORDS).contains(&quote.split_whitespace().count()) {
            return Vec::new();
        }
        self.0
            .get_or_init(|| bible_directory().map_or_else(Vec::new, |dir| load(&dir)))
            .iter()
            .flat_map(|book| book.find(&quote))
            .collect()
    }
}

fn bible_directory() -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        std::env::var_os("HOME")
            .map(|p| PathBuf::from(p).join("Library/Application Support/RenewedVision/RVBibles/v2"))
    } else if cfg!(windows) {
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("RenewedVision/RVBibles/v2"))
    } else {
        None
    }
}

fn normalize(text: &str) -> String {
    let text: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .filter_map(|c| {
            if c.is_alphanumeric() {
                Some(c)
            } else if matches!(c, '\'' | '’' | '‘') {
                None
            } else {
                Some(' ')
            }
        })
        .collect();
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl BookText {
    fn find(&self, quote: &str) -> Vec<PassageReference> {
        let Some(book) = book_by_id(&self.id) else {
            return Vec::new();
        };
        // Map exact whole-word matches back to their smallest verse range. Break the
        // search at gaps, but allow chapter transitions verified by versification.
        let mut full = String::new();
        let mut offsets = Vec::with_capacity(self.verses.len());
        let mut previous: Option<VersePoint> = None;
        for (&point, text) in &self.verses {
            if let Some(prev) = previous {
                let consecutive = (point.chapter == prev.chapter
                    && prev.verse.checked_add(1) == Some(point.verse))
                    || (prev.chapter.checked_add(1) == Some(point.chapter)
                        && point.verse == 1
                        && verse_counts(book.id)
                            .and_then(|c| c.get(prev.chapter.saturating_sub(1) as usize))
                            .is_some_and(|n| prev.verse == u64::from(*n)));
                full.push(if consecutive { ' ' } else { '\n' });
            }
            offsets.push((full.len(), point));
            full.push_str(text);
            previous = Some(point);
        }
        let mut output = Vec::new();
        let first_word = quote.split_whitespace().next().unwrap_or_default();
        if first_word.is_empty() {
            return output;
        }
        let boundary = |at| matches!(full.as_bytes().get(at), None | Some(b' ' | b'\n'));
        for (at, _) in full.match_indices(first_word) {
            let stop = at + quote.len();
            if (at != 0 && !boundary(at - 1)) || !boundary(stop) || !full[at..].starts_with(quote) {
                continue;
            }
            let start = offsets[offsets.partition_point(|(offset, _)| *offset <= at) - 1].1;
            let last = offsets[offsets.partition_point(|(offset, _)| *offset < stop) - 1].1;
            let mut reference = PassageReference {
                book_id: self.id.clone(),
                book_display_name: book.name.to_string(),
                spans: vec![VerseSpan {
                    start,
                    end: (start != last).then_some(last),
                }],
                version: self.version.clone(),
                source_text: String::new(),
                source_start: 0,
                source_end: 0,
                normalized_text: String::new(),
                warnings: Vec::new(),
            };
            reference.normalized_text = format_reference(&reference);
            output.push(reference);
        }
        output
    }
}

fn read_entry(entry: impl Read) -> Option<String> {
    let mut xml = String::new();
    entry
        .take(MAX_ENTRY_BYTES + 1)
        .read_to_string(&mut xml)
        .ok()?;
    (xml.len() as u64 <= MAX_ENTRY_BYTES).then_some(xml)
}

fn abbreviation(xml: &str) -> Option<&'static str> {
    let (_, after) = xml.split_once("<abbreviation>")?;
    let (value, _) = after.split_once("</abbreviation>")?;
    let label = value.trim().to_ascii_uppercase();
    canonical_version(match label.as_str() {
        "NIV11" => "NIV",
        "ESV16" => "ESV",
        other => other,
    })
}

fn load(dir: &Path) -> Vec<BookText> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .flat_map(|entry| load_archive(&entry.path()))
        .collect()
}

fn load_archive(path: &Path) -> Vec<BookText> {
    if path.extension().and_then(|e| e.to_str()) != Some("rvbible") {
        return Vec::new();
    }
    let Some(mut archive) = File::open(path).ok().and_then(|f| ZipArchive::new(f).ok()) else {
        return Vec::new();
    };
    let version = archive.by_name("metadata.xml").ok().and_then(read_entry);
    let version = version
        .as_deref()
        .and_then(abbreviation)
        .map(str::to_string);
    let mut books = BTreeMap::new();
    for i in 0..archive.len() {
        let Ok(entry) = archive.by_index(i) else {
            continue;
        };
        let name = Path::new(entry.name());
        if name.extension().and_then(|s| s.to_str()) != Some("usx") {
            continue;
        }
        let Some(id) = name
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|id| book_by_id(id).is_some())
            .map(str::to_string)
        else {
            continue;
        };
        let Some(verses) = read_entry(entry).and_then(|xml| parse_usx(&xml)) else {
            continue;
        };
        if !verses.is_empty() {
            books.insert(id, verses);
        }
    }
    books
        .into_iter()
        .map(|(id, verses)| BookText {
            id,
            version: version.clone(),
            verses,
        })
        .collect()
}

fn parse_usx(xml: &str) -> Option<BTreeMap<VersePoint, String>> {
    let mut reader = Reader::from_str(xml.trim_start_matches('\u{feff}'));
    let mut out = BTreeMap::<VersePoint, String>::new();
    let (mut chapter, mut verse) = (0, 0);
    let mut in_body = None;
    let mut skip = None;
    let mut depth = 0usize;
    loop {
        match reader.read_event().ok()? {
            event @ (Event::Start(_) | Event::Empty(_)) => {
                let empty = matches!(&event, Event::Empty(_));
                let (Event::Start(tag) | Event::Empty(tag)) = event else {
                    unreachable!()
                };
                if !empty {
                    depth += 1;
                }
                if skip.is_some() {
                    continue;
                }
                let attr = |key: &[u8]| {
                    tag.try_get_attribute(key)
                        .ok()
                        .flatten()
                        .and_then(|a| String::from_utf8(a.value.into_owned()).ok())
                };
                let number = || {
                    attr(b"number")
                        .and_then(|s| s.parse::<u64>().ok())
                        .unwrap_or(0)
                };
                match tag.name().as_ref() {
                    b"chapter" => {
                        chapter = number();
                        verse = 0;
                    }
                    b"verse" => {
                        verse = number();
                    }
                    b"para" if !empty => {
                        let style = attr(b"style").unwrap_or_default();
                        if style.starts_with(['p', 'q', 'm', 'l'])
                            && !matches!(
                                style.as_str(),
                                "qa" | "qd" | "mt" | "mt1" | "mt2" | "ms" | "ms1" | "ms2"
                            )
                        {
                            in_body = Some(depth);
                            if chapter != 0 && verse != 0 {
                                out.entry(VersePoint { chapter, verse })
                                    .or_default()
                                    .push(' ');
                            }
                        }
                    }
                    b"note" | b"figure" | b"ref" if !empty => skip = Some(depth),
                    b"char"
                        if !empty
                            && attr(b"style").is_some_and(|s| {
                                matches!(
                                    s.as_str(),
                                    "va" | "vp" | "ca" | "cp" | "x" | "xt" | "f" | "ft"
                                )
                            }) =>
                    {
                        skip = Some(depth)
                    }
                    _ => {}
                }
            }
            Event::End(_) => {
                if in_body == Some(depth) {
                    in_body = None
                }
                if skip == Some(depth) {
                    skip = None
                }
                depth = depth.checked_sub(1)?;
            }
            Event::Text(text)
                if in_body.is_some() && skip.is_none() && chapter != 0 && verse != 0 =>
            {
                out.entry(VersePoint { chapter, verse })
                    .or_default()
                    .push_str(&text.decode().ok()?);
            }
            Event::GeneralRef(reference)
                if in_body.is_some() && skip.is_none() && chapter != 0 && verse != 0 =>
            {
                let name = reference.decode().ok()?;
                let ch = match name.as_ref() {
                    "amp" => '&',
                    "lt" => '<',
                    "gt" => '>',
                    "quot" => '"',
                    "apos" => '\'',
                    n if n.starts_with("#x") => u32::from_str_radix(&n[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        .unwrap_or(' '),
                    n if n.starts_with('#') => {
                        n[1..].parse().ok().and_then(char::from_u32).unwrap_or(' ')
                    }
                    _ => ' ',
                };
                out.entry(VersePoint { chapter, verse })
                    .or_default()
                    .push(ch);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if depth != 0 {
        return None;
    }
    out.retain(|_, text| {
        *text = normalize(text);
        !text.is_empty()
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn looks_up_licensed_bible_archives_without_indexing_notes_or_headings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("fixture.rvbible");
        let mut archive = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default();
        archive.start_file("metadata.xml", options).unwrap();
        archive
            .write_all(b"<identification><abbreviation>NIV11</abbreviation></identification>")
            .unwrap();
        archive
            .start_file("release/USX_1/JHN.usx", options)
            .unwrap();
        archive.write_all(br#"<usx><chapter number="3"/><para style="p"><verse number="1"/>A prophet&apos;s <char style="wj">words were spoken</char> to the waiting crowd.<note>These extra words are not part of the verse at all</note><verse eid="JHN 3:1"/><verse number="2"/>The crowd waited for the early morning bells in silence.</para><para style="s1">These extra words are not part of the verse at all.</para></usx>"#).unwrap();
        archive.finish().unwrap();
        let books = load(dir.path());
        assert_eq!(books.len(), 1);
        let refs = |quote| {
            books[0]
                .find(&normalize(quote))
                .into_iter()
                .map(|r| r.normalized_text)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            refs("A prophet’s words were spoken to the waiting crowd!"),
            ["John 3:1 NIV"]
        );
        assert_eq!(
            refs("spoken to the waiting crowd; the crowd waited for the early morning"),
            ["John 3:1-2 NIV"]
        );
        assert!(refs("These extra words are not part of the verse at all").is_empty());
        assert!(refs("prophet's words were spoken to the waiting crow").is_empty());
        assert!(WordingLookup::default()
            .find("too short to match")
            .is_empty());
    }
}
