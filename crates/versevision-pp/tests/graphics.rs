//! Pictures and videos added as slides: the copies in ProPresenter's media folder, the order of the slides among the verses and points,
//! the guess from the names, and taking an import's copies back out.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use versevision_core::config::AppConfig;
use versevision_core::plan::{
    Decision, DecisionKind, NotesImportResult, PlannedSlide, SlideKind, Tier,
};
use versevision_pp::clock::VirtualClock;
use versevision_pp::graphics::{
    insert_graphics, ledger_path, ledger_record, ledger_release, media_assets_folder,
    stage_graphics, suggest_anchors, Anchor, Graphic, GraphicKind, StagedGraphic,
};
use versevision_pp::model::read_presentation;
use versevision_pp::process::FixedProbe;
use versevision_pp::transport::LocalTransport;
use versevision_pp::Message;

fn sample() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/sample/Sample.pro")
}

fn transport(root: &Path) -> LocalTransport {
    let mut config = AppConfig::default();
    config.node.library_root = root.join("Libraries").to_string_lossy().into_owned();
    config.node.theme_root = root.join("Themes").to_string_lossy().into_owned();
    config.node.backup_dir = root.join("backups").to_string_lossy().into_owned();
    LocalTransport::new(
        &config.propresenter,
        &config.node,
        Arc::new(VirtualClock::new(1_784_419_571, "t")),
        Arc::new(FixedProbe::new(false)),
        root.to_path_buf(),
    )
}

fn png(width: u32, height: u32, filler: u8) -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    b.extend(width.to_be_bytes());
    b.extend(height.to_be_bytes());
    b.extend([8, 6, 0, 0, 0, filler, 0, 0, 0]);
    b.extend(b"\0\0\0\0IEND\xaeB`\x82");
    b
}

fn graphic(id: usize, name: &str, filler: u8) -> Graphic {
    Graphic::read(id, name, GraphicKind::Image, png(1920, 1080, filler)).unwrap()
}

#[test]
fn copies_go_to_media_assets_and_nothing_is_overwritten() {
    let root = tempfile::tempdir().unwrap();
    let t = transport(root.path());
    let folder = media_assets_folder(&t);
    assert_eq!(Path::new(&folder), root.path().join("Media/Assets"));
    let work = tempfile::tempdir().unwrap();

    // a different picture already has the name; an identical one is reused
    fs::create_dir_all(&folder).unwrap();
    fs::write(
        Path::new(&folder).join("Portrait.png"),
        b"someone else's picture",
    )
    .unwrap();
    let same = graphic(1, "Same.png", 7);
    fs::write(Path::new(&folder).join("Same.png"), same.bytes.as_slice()).unwrap();

    let items = vec![
        (graphic(0, "Portrait.png", 1), Anchor::End),
        (same, Anchor::End),
        (graphic(2, "Other Folder/Portrait.png", 2), Anchor::End),
    ];
    let staged = stage_graphics(&t, &items, work.path()).unwrap();
    let names: Vec<&str> = staged.iter().map(|s| s.stored_name.as_str()).collect();
    assert_eq!(names, ["Portrait 2.png", "Same.png", "Portrait 3.png"]);
    assert_eq!(
        staged.iter().map(|s| s.created).collect::<Vec<_>>(),
        [true, false, true]
    );
    assert_eq!(staged[0].relative_path, "Media/Assets/Portrait 2.png");
    assert_eq!(
        fs::read(Path::new(&folder).join("Portrait.png")).unwrap(),
        b"someone else's picture"
    );
    assert_eq!(
        fs::read(Path::new(&folder).join("Portrait 2.png")).unwrap(),
        items[0].0.bytes.as_slice()
    );
    // nothing is left in the work folder
    assert_eq!(fs::read_dir(work.path()).unwrap().count(), 0);
}

#[test]
fn an_undo_removes_only_the_copies_that_import_made() {
    let root = tempfile::tempdir().unwrap();
    let t = transport(root.path());
    let work = tempfile::tempdir().unwrap();
    let history = root.path().join("history.json");
    let ledger = ledger_path(&history);

    let first = stage_graphics(
        &t,
        &[
            (graphic(0, "A.png", 1), Anchor::End),
            (graphic(1, "B.png", 2), Anchor::End),
        ],
        work.path(),
    )
    .unwrap();
    ledger_record(&ledger, "first", &first);
    // a second import reuses A.png
    let second = stage_graphics(&t, &[(graphic(0, "A.png", 1), Anchor::End)], work.path()).unwrap();
    assert!(!second[0].created);
    ledger_record(&ledger, "second", &second);

    let notes = ledger_release(&ledger, &t, "first");
    let folder = media_assets_folder(&t);
    assert!(Path::new(&folder).join("A.png").exists(), "{notes:?}");
    assert!(!Path::new(&folder).join("B.png").exists(), "{notes:?}");
    assert!(notes
        .iter()
        .any(|n| n.contains("kept") && n.contains("A.png")));

    // when the person changed the file in the meantime it stays
    let third = stage_graphics(&t, &[(graphic(0, "C.png", 3), Anchor::End)], work.path()).unwrap();
    ledger_record(&ledger, "third", &third);
    fs::write(Path::new(&folder).join("C.png"), b"edited by hand").unwrap();
    let notes = ledger_release(&ledger, &t, "third");
    assert!(Path::new(&folder).join("C.png").exists());
    assert!(
        notes
            .iter()
            .any(|n| n.contains("left") && n.contains("C.png")),
        "{notes:?}"
    );

    // the last import that showed A.png: now it can go
    ledger_release(&ledger, &t, "second");
    assert!(!Path::new(&folder).join("A.png").exists());
    assert!(ledger_release(&ledger, &t, "second").is_empty());
}

fn staged(id: usize, name: &str, anchor: Anchor) -> StagedGraphic {
    StagedGraphic {
        graphic: graphic(id, name, id as u8),
        anchor,
        relative_path: format!("Media/Assets/{name}"),
        absolute_path: format!("/x/Media/Assets/{name}"),
        stored_name: name.to_string(),
        created: true,
    }
}

/// The sample presentation with three generated groups appended (so the first generated group is the old group count).
fn presentation_with_three_groups() -> (Message, usize, Vec<String>) {
    let mut presentation = read_presentation(&fs::read(sample()).unwrap()).unwrap();
    let first = presentation.len("cue_groups");
    let mut cues = Vec::new();
    for i in 0..3 {
        let mut group = Message::new_named("rv.data.Presentation.CueGroup").unwrap();
        let id = format!("00000000-0000-0000-0000-00000000010{i}");
        group.add("cue_identifiers").set_str("string", &id);
        presentation.push("cue_groups", group);
        cues.push(id);
    }
    (presentation, first, cues)
}

fn group_cues(presentation: &Message) -> Vec<String> {
    presentation
        .msgs("cue_groups")
        .iter()
        .map(|g| {
            g.msgs("cue_identifiers")
                .first()
                .map(|c| c.str("string").to_string())
                .unwrap_or_default()
        })
        .collect()
}

#[test]
fn graphics_land_between_the_verses_and_points_where_they_were_placed() {
    let (mut presentation, first, generated) = presentation_with_three_groups();
    let old_groups = first;
    let cues_before = presentation.len("cues");
    let mut counter = 0u32;
    let mut ids = move || {
        counter += 1;
        format!("11111111-0000-0000-0000-{counter:012}")
    };
    // passages 0, 2 and 5 are the generated groups
    let items = vec![
        staged(0, "start.png", Anchor::Start),
        staged(1, "after-two.png", Anchor::After(2)),
        staged(2, "after-three-missing.png", Anchor::After(3)), // passage 3 was switched off: follows passage 2
        staged(3, "before-everything-else.png", Anchor::After(0)),
        staged(4, "end.png", Anchor::End),
        staged(5, "early.png", Anchor::After(0)), // nothing is before passage 0 except itself: after the first
    ];
    let new_cues = insert_graphics(&mut presentation, &items, first, &[0, 2, 5], &mut ids).unwrap();
    assert_eq!(new_cues.len(), 6);
    assert_eq!(presentation.len("cues"), cues_before + 6);
    let cue_names: Vec<String> = presentation
        .msgs("cues")
        .iter()
        .skip(cues_before)
        .map(|c| c.str("name").to_string())
        .collect();
    assert_eq!(cue_names[0], "start.png");
    // read the order of the groups after the old ones, naming each graphic by its cue
    let by_cue: std::collections::BTreeMap<String, String> = presentation
        .msgs("cues")
        .iter()
        .skip(cues_before)
        .map(|c| {
            (
                c.msg("uuid").unwrap().str("string").to_string(),
                c.str("name").to_string(),
            )
        })
        .collect();
    let order: Vec<String> = group_cues(&presentation)
        .into_iter()
        .skip(old_groups)
        .map(|id| {
            by_cue.get(&id).cloned().unwrap_or_else(|| {
                let index = generated.iter().position(|g| *g == id).unwrap();
                format!("generated {index}")
            })
        })
        .collect();
    assert_eq!(
        order,
        [
            "start.png",
            "generated 0",
            "before-everything-else.png",
            "early.png",
            "generated 1",
            "after-two.png",
            "after-three-missing.png",
            "generated 2",
            "end.png",
        ]
    );
    // the old groups are untouched and every graphic stands alone in its group
    assert_eq!(group_cues(&presentation).len(), old_groups + 3 + 6);
    let bytes = presentation.encode();
    assert_eq!(
        read_presentation(&bytes).unwrap().len("cues"),
        cues_before + 6
    );
}

fn planned(passage: usize, kind: SlideKind, reference: &str, body: &str) -> PlannedSlide {
    PlannedSlide {
        kind,
        body_text: body.into(),
        reference_text: reference.into(),
        version_text: String::new(),
        copyright_text: None,
        source_passage_index: passage,
        verse_keys: Vec::new(),
    }
}

fn decision(id: usize, kind: DecisionKind, title: &str, first: usize) -> Decision {
    Decision {
        id,
        line: id + 1,
        kind,
        title: title.into(),
        text: title.into(),
        tier: Tier::Good,
        reasons: Vec::new(),
        first_slide: first,
        slide_count: 1,
        correction: None,
        add_text: String::new(),
    }
}

fn notes() -> NotesImportResult {
    let mut result = NotesImportResult::empty();
    result.slide_plan.slides = vec![
        planned(
            0,
            SlideKind::Point,
            "",
            "Charles Finney and the revival of Rochester",
        ),
        planned(
            1,
            SlideKind::Verse,
            "Romans 8:1",
            "There is therefore now no condemnation",
        ),
        planned(2, SlideKind::Point, "", "Keys to sustained revival"),
        planned(3, SlideKind::Point, "", "Pray without ceasing"),
    ];
    result.decisions = vec![
        decision(
            0,
            DecisionKind::Point,
            "Charles Finney and the revival of Rochester",
            0,
        ),
        decision(1, DecisionKind::Verse, "Romans 8:1 NIV", 1),
        decision(2, DecisionKind::Point, "Keys to sustained revival", 2),
        decision(3, DecisionKind::Point, "Pray without ceasing", 3),
    ];
    result
}

#[test]
fn the_names_say_where_a_graphic_belongs_and_why() {
    let graphics: Vec<Graphic> = [
        "Finney portrait.jpg",
        "romans-8-1.png",
        "IMG_20261207.jpg",
        "point 3 - prayer.png",
        "point 9.png",
        "intro.png",
        "Closing invitation.png",
        "sunset over lake.png",
    ]
    .iter()
    .enumerate()
    .map(|(i, name)| graphic(i, name, i as u8))
    .collect();
    let suggestions = suggest_anchors(&notes(), &graphics);
    let anchors: Vec<Anchor> = suggestions.iter().map(|s| s.anchor).collect();
    assert_eq!(
        anchors,
        [
            Anchor::After(0), // "Finney" appears in the first point
            Anchor::After(1), // Romans 8:1
            Anchor::End,      // a camera number says nothing
            Anchor::After(3), // "point 3" is the third point: "Pray without ceasing"
            Anchor::End,      // there is no ninth point
            Anchor::Start,
            Anchor::End,
            Anchor::End,
        ]
    );
    let matched: Vec<bool> = suggestions.iter().map(|s| s.matched).collect();
    assert_eq!(matched, [true, true, false, true, false, true, true, false]);
    assert!(
        suggestions[0].reason.contains("Charles Finney"),
        "{}",
        suggestions[0].reason
    );
    assert!(
        suggestions[4].reason.contains("fewer points"),
        "{}",
        suggestions[4].reason
    );
    assert!(suggestions[7].reason.contains("No match"));
    let _unused: BTreeSet<usize> = BTreeSet::new();
}
