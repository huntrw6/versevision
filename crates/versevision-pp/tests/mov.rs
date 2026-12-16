//! QuickTime movies become MP4s before they go to ProPresenter. The sample movies in `tests/fixtures/mov` are tiny ones made with ffmpeg.

use std::path::{Path, PathBuf};
use std::process::Command;

use versevision_pp::graphics::{Graphic, GraphicKind};
use versevision_pp::mov::{is_quicktime, prepare, Prepared};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/mov")
            .join(name),
    )
    .unwrap()
}

fn has(tool: &str) -> bool {
    Command::new(tool)
        .arg("-version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn scratch(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("vv-mov-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// ffmpeg's hash of every decoded picture and sound sample, which stays the same only if the movie's contents do.
fn frame_hashes(path: &Path) -> String {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:v:0", "-f", "framemd5", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ffmpeg could not decode {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stderr.is_empty(),
        "ffmpeg complained about {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| l.rsplit(',').next().unwrap_or("").trim().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

fn audio_hashes(path: &Path) -> String {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "md5", "-"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn rewrapped(name: &str) -> (Vec<u8>, Vec<String>) {
    match prepare(&fixture(name)) {
        Prepared::Rewrapped { bytes, dropped } => (bytes, dropped),
        Prepared::AsIs => panic!("{name} was not seen as a QuickTime movie"),
        Prepared::NeedsEncoding(why) => panic!("{name} should re-wrap but: {why}"),
    }
}

#[test]
fn quicktime_movies_are_told_from_mp4s() {
    for name in [
        "h264-aac.mov",
        "silent.mov",
        "hevc-aac.mov",
        "timecode.mov",
        "prores.mov",
        "pcm-sound.mov",
        "apple-h264-aac.mov",
    ] {
        assert!(is_quicktime(&fixture(name)), "{name}");
    }
    assert!(!is_quicktime(&fixture("already.mp4")));
    assert!(!is_quicktime(b"not a movie at all"));
    assert!(!is_quicktime(b""));
    assert!(matches!(prepare(&fixture("already.mp4")), Prepared::AsIs));
}

#[test]
fn h264_and_hevc_movies_are_rewrapped_with_the_same_picture_and_sound() {
    for name in [
        "h264-aac.mov",
        "silent.mov",
        "hevc-aac.mov",
        "timecode.mov",
        "apple-h264-aac.mov",
        "apple-hevc-aac.mov",
    ] {
        let (mp4, _) = rewrapped(name);
        assert_eq!(&mp4[4..8], b"ftyp");
        assert_eq!(&mp4[8..12], b"mp42", "{name}");
        assert!(!is_quicktime(&mp4), "{name}");
        // the new file reads as a video of the same size, length and codec
        let original = versevision_pp::graphics::video_info(&fixture(name)).expect("original");
        let new = versevision_pp::graphics::video_info(&mp4).expect("rewrapped");
        assert_eq!((original.0, original.1), (new.0, new.1), "{name}");
        assert_eq!(original.2.codec, new.2.codec, "{name}");
        assert!(
            (original.2.duration - new.2.duration).abs() < 0.01,
            "{name}"
        );
        // and wrapping it again changes nothing
        assert!(matches!(prepare(&mp4), Prepared::AsIs), "{name}");
    }
}

#[test]
fn the_timecode_track_is_left_behind_and_said_so() {
    let (_, dropped) = rewrapped("timecode.mov");
    assert_eq!(dropped, vec!["a timecode track".to_string()], "{dropped:?}");
}

#[test]
fn rewrapped_movies_decode_to_exactly_the_same_pictures_and_sound() {
    if !has("ffmpeg") {
        eprintln!("ffmpeg is not installed: skipping the decode comparison");
        return;
    }
    for name in [
        "h264-aac.mov",
        "silent.mov",
        "hevc-aac.mov",
        "timecode.mov",
        "apple-h264-aac.mov",
        "apple-hevc-aac.mov",
    ] {
        let (mp4, _) = rewrapped(name);
        let before = scratch(name, &fixture(name));
        let after = scratch(&format!("{name}.mp4"), &mp4);
        assert_eq!(
            frame_hashes(&before),
            frame_hashes(&after),
            "{name}: pictures differ"
        );
        if name != "silent.mov" {
            assert_eq!(
                audio_hashes(&before),
                audio_hashes(&after),
                "{name}: sound differs"
            );
        }
        if has("ffprobe") {
            let probe = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-show_entries",
                    "stream=codec_type",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&after)
                .output()
                .unwrap();
            let listing = String::from_utf8_lossy(&probe.stdout).to_string();
            let mut kinds = listing.split_whitespace().collect::<Vec<_>>();
            kinds.sort();
            let kinds = kinds.join(",");
            assert_eq!(
                kinds,
                if name == "silent.mov" {
                    "video"
                } else {
                    "audio,video"
                },
                "{name}"
            );
        }
    }
}

#[test]
fn movies_that_cannot_be_rewrapped_say_why() {
    for (name, word) in [
        ("prores.mov", "prores"),
        ("pcm-sound.mov", "sound"),
        ("fragmented.mov", "fragmented"),
    ] {
        match prepare(&fixture(name)) {
            Prepared::NeedsEncoding(why) => {
                assert!(why.to_lowercase().contains(word), "{name}: {why}")
            }
            Prepared::AsIs => {
                assert_eq!(name, "fragmented.mov", "{name} must be seen as QuickTime")
            } // ffmpeg's fragmented MOV may write an mp4 brand
            Prepared::Rewrapped { .. } => panic!("{name} cannot be re-wrapped"),
        }
    }
}

#[test]
fn a_graphic_from_a_mov_is_an_mp4_with_a_note() {
    let g = Graphic::read(
        0,
        "Sermon/Opening clip.MOV",
        GraphicKind::Video,
        fixture("h264-aac.mov"),
    )
    .unwrap();
    assert_eq!(g.name, "Opening clip.mp4");
    assert_eq!(g.path, "Sermon/Opening clip.mp4");
    assert!(
        g.note
            .as_deref()
            .unwrap()
            .contains("Converted from MOV to MP4"),
        "{:?}",
        g.note
    );
    assert_eq!(&g.bytes[8..12], b"mp42");
    assert_eq!((g.width, g.height), (128, 72));
    // an MP4 is used as it is
    let mp4 = Graphic::read(1, "clip.mp4", GraphicKind::Video, fixture("already.mp4")).unwrap();
    assert_eq!(mp4.name, "clip.mp4");
    assert!(mp4.note.is_none());
    assert_eq!(mp4.bytes.as_slice(), fixture("already.mp4").as_slice());
    // an MP4 that was named .mov is renamed, not touched
    let renamed = Graphic::read(2, "oops.mov", GraphicKind::Video, fixture("already.mp4")).unwrap();
    assert_eq!(renamed.name, "oops.mp4");
    assert_eq!(renamed.bytes.as_slice(), fixture("already.mp4").as_slice());
    // a QuickTime movie with an MP4 name is still re-wrapped
    let sneaky = Graphic::read(3, "clip.mp4", GraphicKind::Video, fixture("h264-aac.mov")).unwrap();
    assert_eq!(&sneaky.bytes[8..12], b"mp42");
}

#[test]
fn a_prores_movie_is_re_encoded_when_a_converter_exists_and_left_out_with_the_reason_when_not() {
    let result = Graphic::read(0, "intro.mov", GraphicKind::Video, fixture("prores.mov"));
    if versevision_pp::mov::can_encode() {
        let g = result.expect("a converter is installed, so this should convert");
        assert_eq!(g.name, "intro.mp4");
        assert_eq!(g.video.as_ref().unwrap().codec, "h264");
        assert!(g.note.as_deref().unwrap().contains("re-encoded"));
    } else {
        let why = result.expect_err("without a converter it is left out");
        assert!(
            why.contains("intro.mov") && why.contains("converter"),
            "{why}"
        );
    }
}

#[test]
fn damaged_and_hostile_files_never_panic() {
    let samples = [
        "h264-aac.mov",
        "apple-hevc-aac.mov",
        "timecode.mov",
        "prores.mov",
        "already.mp4",
    ]
    .map(fixture);
    for original in &samples {
        // cut anywhere
        for len in (0..original.len()).step_by(3).chain([original.len() - 1]) {
            let cut = &original[..len];
            let _ = is_quicktime(cut);
            let _ = prepare(cut);
            let _ = versevision_pp::graphics::video_info(cut);
        }
        // flip bytes anywhere (a small deterministic generator)
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for _ in 0..1500 {
            let mut copy = original.clone();
            for _ in 0..3 {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                let at = (state % copy.len() as u64) as usize;
                copy[at] = (state >> 24) as u8;
            }
            if let Prepared::Rewrapped { bytes, .. } = prepare(&copy) {
                let _ = versevision_pp::graphics::video_info(&bytes);
            }
        }
    }
    // sizes that lie
    for bad in [
        vec![0u8; 3],
        vec![0, 0, 0, 1, b'm', b'o', b'o', b'v'],
        [&u32::MAX.to_be_bytes()[..], b"moov"].concat(),
        [&0u32.to_be_bytes()[..], b"ftyp", b"qt  "].concat(),
        [
            &8u32.to_be_bytes()[..],
            b"moov",
            &9u32.to_be_bytes()[..],
            b"mdat",
        ]
        .concat(),
    ] {
        let _ = is_quicktime(&bad);
        let _ = prepare(&bad);
    }
}

/// `VV_MOV_OUT=/some/dir cargo test --test mov -- --ignored`: write every re-wrapped sample out, to open them in a real player.
#[test]
#[ignore]
fn write_the_rewrapped_samples_out_for_a_player() {
    let Ok(dir) = std::env::var("VV_MOV_OUT") else {
        return;
    };
    for name in [
        "h264-aac.mov",
        "silent.mov",
        "hevc-aac.mov",
        "timecode.mov",
        "apple-h264-aac.mov",
        "apple-hevc-aac.mov",
    ] {
        let (mp4, _) = rewrapped(name);
        std::fs::write(Path::new(&dir).join(name.replace(".mov", ".mp4")), mp4).unwrap();
    }
}
