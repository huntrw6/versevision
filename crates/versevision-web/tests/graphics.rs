//! Pictures and videos dropped with sermon notes, or alone, one by one: the review, the placement among the verses and points, the copies in
//! ProPresenter's media folder, adding to a playlist, and undo (`tests/common` holds the scripted ProPresenter).

mod common;
use common::*;

use std::fs;

use serde_json::{json, Value};
use versevision_pp::model::read_presentation;

async fn plan_drop(router: &axum::Router, query: &str, files: &[(&str, Vec<u8>)]) -> Value {
    let done = try_plan_drop(router, query, files).await;
    assert_eq!(done["state"], "done", "{done}");
    done
}

/// The plan job's last state, whatever it was.
async fn try_plan_drop(router: &axum::Router, query: &str, files: &[(&str, Vec<u8>)]) -> Value {
    let batch = drop_files(router, files).await;
    let answer = send(
        router,
        axum::http::Method::POST,
        &format!("/api/plan?batch={batch}&{query}"),
        &[
            ("host", "localhost:8777"),
            ("origin", "http://localhost:8777"),
        ],
        Vec::new(),
    )
    .await;
    assert_eq!(answer.status, 202, "{}", answer.text());
    let job = answer.json()["job"].as_str().unwrap().to_string();
    let mut done = finished(router, &job).await;
    done["id"] = json!(job);
    done
}

async fn apply(router: &axum::Router, job: &Value, extra: Value) -> Value {
    let mut body = json!({"job": job["id"], "accept_flags": true});
    for (k, v) in extra.as_object().unwrap() {
        body[k] = v.clone();
    }
    let answer = post_json(router, "/api/apply", &body).await;
    assert_eq!(answer.status, 202, "{}", answer.text());
    let done = finished(router, answer.json()["job"].as_str().unwrap()).await;
    assert_eq!(done["state"], "done", "{done}");
    done["result"].clone()
}

fn cues_of(path: &std::path::Path) -> Vec<String> {
    read_presentation(&fs::read(path).unwrap())
        .unwrap()
        .msgs("cues")
        .iter()
        .map(|c| c.str("name").to_string())
        .collect()
}

/// The slide names of a file in the order ProPresenter shows them (group by group).
fn show_order(path: &std::path::Path) -> Vec<String> {
    let presentation = read_presentation(&fs::read(path).unwrap()).unwrap();
    let names: std::collections::BTreeMap<String, String> = presentation
        .msgs("cues")
        .iter()
        .map(|c| {
            (
                c.msg("uuid").unwrap().str("string").to_string(),
                c.str("name").to_string(),
            )
        })
        .collect();
    presentation
        .msgs("cue_groups")
        .iter()
        .flat_map(|g| {
            g.msgs("cue_identifiers")
                .into_iter()
                .map(|c| names[c.str("string")].clone())
        })
        .collect()
}

/// Like `show_order`, naming each slide by the label of its first action (a verse shows its reference, a picture its file name).
fn labelled_order(path: &std::path::Path) -> Vec<String> {
    let presentation = read_presentation(&fs::read(path).unwrap()).unwrap();
    let labels: std::collections::BTreeMap<String, String> = presentation
        .msgs("cues")
        .iter()
        .map(|c| {
            let label = c
                .msgs("actions")
                .first()
                .and_then(|a| a.msg("label"))
                .map(|l| l.str("text").to_string())
                .unwrap_or_default();
            (c.msg("uuid").unwrap().str("string").to_string(), label)
        })
        .collect();
    presentation
        .msgs("cue_groups")
        .iter()
        .flat_map(|g| {
            g.msgs("cue_identifiers")
                .into_iter()
                .map(|c| labels[c.str("string")].clone())
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_alone_make_a_new_presentation_in_the_chosen_playlist() {
    let h = Harness::new("new");
    let router = h.router();
    let job = plan_drop(
        &router,
        "mode=new&playlist=PL1&library=Verses",
        &[
            ("Easter/02 empty tomb.png", png(1920, 1080, 2)),
            ("Easter/01 cross.png", png(1280, 720, 1)),
            ("Easter/.DS_Store", b"junk".to_vec()),
            ("Easter/logo.webp", b"RIFFxxxxWEBP".to_vec()),
            ("Easter/fake.png", b"<html>not a picture</html>".to_vec()),
        ],
    )
    .await;
    let r = &job["result"];
    assert_eq!(r["summary"]["slides"], 0);
    assert_eq!(
        r["title"], "Easter",
        "the folder the files came in names the presentation"
    );
    let items = r["graphics"]["items"].as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["01 cross.png", "02 empty tomb.png"],
        "natural order of the drop"
    );
    assert_eq!(items[0]["width"], 1280);
    let skipped: Vec<(&str, &str)> = r["graphics"]["skipped"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["name"].as_str().unwrap(), s["reason"].as_str().unwrap()))
        .collect();
    assert_eq!(skipped.len(), 2, "{skipped:?}");
    assert!(skipped
        .iter()
        .any(|(n, why)| n.ends_with("logo.webp") && why.contains("PNG or JPEG")));
    assert!(skipped
        .iter()
        .any(|(n, why)| n.ends_with("fake.png") && why.contains("not a picture")));
    // the review can show the picture
    let thumb = get(
        &router,
        &format!("/api/graphic/{}/0", job["id"].as_str().unwrap()),
    )
    .await;
    assert_eq!(thumb.status, 200);
    assert_eq!(thumb.headers["content-type"], "image/png");

    let done = apply(&router, &job, json!({})).await;
    assert_eq!(done["mode"], "new");
    assert_eq!(done["presentation_name"], "Easter");
    assert_eq!(done["cue_count_after"], 2);
    assert_eq!(done["verified"], true, "{done}");
    let file = h.root.path().join("Libraries/Verses/Easter.pro");
    assert_eq!(show_order(&file), ["01 cross.png", "02 empty tomb.png"]);
    let media = h.root.path().join("Media/Assets");
    assert_eq!(
        fs::read(media.join("01 cross.png")).unwrap(),
        png(1280, 720, 1)
    );
    assert!(media.join("02 empty tomb.png").exists());
    assert!(!media.join("logo.webp").exists());
    // it is in the playlist the person had selected
    let playlist = h.fake.playlist_items();
    let names: Vec<String> = playlist
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["id"]["name"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(names.last().unwrap(), "Easter", "{names:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn notes_and_pictures_dropped_together_share_one_presentation_in_order() {
    let h = Harness::new("new");
    let router = h.router();
    let job = plan_drop(
        &router,
        "mode=new&version=NIV&library=Verses",
        &[
            ("notes.txt", NOTES.as_bytes().to_vec()),
            ("faith-banner.png", png(1920, 1080, 1)),
            ("romans 8 28.png", png(1920, 1080, 2)),
            ("sunset.png", png(1920, 1080, 3)),
            ("closing.png", png(1920, 1080, 4)),
        ],
    )
    .await;
    let r = &job["result"];
    assert!(r["summary"]["slides"].as_u64().unwrap() >= 3);
    let items = r["graphics"]["items"].as_array().unwrap();
    let anchor = |name: &str| items.iter().find(|i| i["name"] == name).unwrap()["anchor"].clone();
    assert_eq!(anchor("closing.png")["at"], "end");
    assert_eq!(anchor("sunset.png")["at"], "end");
    assert_eq!(
        items.iter().find(|i| i["name"] == "sunset.png").unwrap()["matched"],
        false
    );
    let faith = items
        .iter()
        .find(|i| i["name"] == "faith-banner.png")
        .unwrap();
    assert_eq!(faith["anchor"]["at"], "after", "{faith}");
    assert_eq!(faith["matched"], true);
    assert!(r["graphics"]["places"].as_array().unwrap().len() >= 3);

    // the person puts the Romans picture after Romans 8:28, the banner at the start and the sunset at the end, and drops the closing one
    let id_of = |name: &str| {
        items.iter().find(|i| i["name"] == name).unwrap()["id"]
            .as_u64()
            .unwrap()
    };
    let romans = r["graphics"]["places"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["label"].as_str().unwrap().contains("Romans 8:28"))
        .unwrap()["passage"]
        .as_u64()
        .unwrap();
    let placements = json!([
        {"id": id_of("sunset.png"), "at": "end"},
        {"id": id_of("faith-banner.png"), "at": "start"},
        {"id": id_of("romans 8 28.png"), "at": "after", "passage": romans},
    ]);
    let done = apply(&router, &job, json!({"graphics": placements})).await;
    assert_eq!(done["verified"], true, "{done}");
    let file = h.root.path().join(format!(
        "Libraries/Verses/{}.pro",
        done["presentation_name"].as_str().unwrap()
    ));
    let order = labelled_order(&file);
    assert_eq!(order.first().unwrap(), "faith-banner.png", "{order:?}");
    assert_eq!(order.last().unwrap(), "sunset.png", "{order:?}");
    let at = order
        .iter()
        .position(|l| l.starts_with("Romans 8:28"))
        .expect("the Romans slide is there");
    assert_eq!(order[at + 1], "romans 8 28.png", "{order:?}");
    assert!(!order.iter().any(|l| l == "closing.png"));
    assert_eq!(
        order.len() as u64,
        r["summary"]["slides"].as_u64().unwrap() + 3,
        "{order:?}"
    );
    let media = h.root.path().join("Media/Assets");
    assert!(media.join("faith-banner.png").exists() && media.join("sunset.png").exists());
    assert!(
        !media.join("closing.png").exists(),
        "a graphic the person dropped from the list is not copied"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pictures_are_appended_to_the_chosen_presentation_and_an_undo_takes_the_copies_out() {
    let h = Harness::new("append");
    let router = h.router();
    let presentations = get(&router, "/api/presentations").await.json();
    let target = presentations["presentations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Sample")
        .unwrap()["uuid"]
        .as_str()
        .unwrap()
        .to_string();
    let before = cues_of(&h.root.path().join("Libraries/Verses/Sample.pro")).len();
    let job = plan_drop(
        &router,
        &format!("mode=append&target={target}"),
        &[
            ("one.png", png(800, 600, 1)),
            ("two.jpg", {
                // a JPEG header: SOI, SOF0 (height 300, width 500)
                vec![
                    0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x01, 0x2C, 0x01, 0xF4, 0x03, 0, 0,
                    0, 0, 0, 0, 0, 0, 0, 0xFF, 0xD9,
                ]
            }),
        ],
    )
    .await;
    assert_eq!(job["result"]["graphics"]["items"][1]["width"], 500);
    assert_eq!(job["result"]["target"]["name"], "Sample");
    let done = apply(&router, &job, json!({})).await;
    assert_eq!(
        done["cue_count_before"].as_u64().unwrap() as usize,
        before,
        "{done}"
    );
    assert_eq!(
        done["cue_count_after"].as_u64().unwrap() as usize,
        before + 2
    );
    let media = h.root.path().join("Media/Assets");
    assert!(media.join("one.png").exists() && media.join("two.jpg").exists());

    // undo
    let history = get(&router, "/api/history").await.json();
    let import = history
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["status"] == "active")
        .unwrap()["id"]
        .clone();
    let undone = post_json(&router, "/api/undo", &json!({"id": import})).await;
    assert_eq!(undone.status, 202, "{}", undone.text());
    let result = finished(&router, undone.json()["job"].as_str().unwrap()).await;
    assert_eq!(result["state"], "done", "{result}");
    assert!(
        !media.join("one.png").exists(),
        "the import's own copies are removed by its undo"
    );
    assert!(!media.join("two.jpg").exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_drop_that_holds_nothing_usable_says_why_and_a_gone_drop_is_refused() {
    let h = Harness::new("new");
    let router = h.router();
    let batch = drop_files(
        &router,
        &[("song.mp3", b"x".to_vec()), ("deck.pptx", b"x".to_vec())],
    )
    .await;
    let answer = send(
        &router,
        axum::http::Method::POST,
        &format!("/api/plan?batch={batch}&mode=new"),
        &[
            ("host", "localhost:8777"),
            ("origin", "http://localhost:8777"),
        ],
        Vec::new(),
    )
    .await;
    assert_eq!(answer.status, 400);
    let message = answer.json()["error"].as_str().unwrap().to_string();
    assert!(
        message.contains("song.mp3") && message.contains("deck.pptx"),
        "{message}"
    );
    // the drop was used up
    let again = send(
        &router,
        axum::http::Method::POST,
        &format!("/api/plan?batch={batch}&mode=new"),
        &[
            ("host", "localhost:8777"),
            ("origin", "http://localhost:8777"),
        ],
        Vec::new(),
    )
    .await;
    assert_eq!(again.status, 400);
    assert!(again.json()["error"]
        .as_str()
        .unwrap()
        .contains("no longer available"));
    let sent = send_file(&router, "nosuchdrop", "a.png", &png(1, 1, 0)).await;
    assert_eq!(sent.status, 400);
    // a second notes file is reported, not silently dropped
    let job = plan_drop(
        &router,
        "mode=new&version=NIV&library=Verses",
        &[
            ("a notes.txt", NOTES.as_bytes().to_vec()),
            ("b notes.txt", NOTES.as_bytes().to_vec()),
        ],
    )
    .await;
    let skipped = job["result"]["graphics"]["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1);
    assert!(skipped[0]["reason"]
        .as_str()
        .unwrap()
        .contains("Only one notes file"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replace_keeps_the_picture_next_to_its_verse_after_the_old_slides_are_cleared() {
    let h = Harness::new("replace");
    let router = h.router();
    let presentations = get(&router, "/api/presentations").await.json();
    let target = presentations["presentations"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Sample")
        .unwrap()["uuid"]
        .as_str()
        .unwrap()
        .to_string();
    let job = plan_drop(
        &router,
        &format!("mode=replace&target={target}&version=NIV"),
        &[
            ("notes.txt", NOTES.as_bytes().to_vec()),
            ("opening.png", png(1920, 1080, 1)),
            ("end.png", png(1920, 1080, 2)),
        ],
    )
    .await;
    let done = apply(&router, &job, json!({})).await;
    assert_eq!(done["mode"], "replace");
    assert_eq!(done["verified"], true, "{done}");
    let file = h.root.path().join("Libraries/Verses/Sample.pro");
    let order = labelled_order(&file);
    assert!(
        order.iter().any(|l| l == "opening.png") && order.iter().any(|l| l == "end.png"),
        "{order:?}"
    );
    assert_eq!(order.last().unwrap(), "end.png", "{order:?}");
    let before_end = order.iter().position(|l| l == "end.png").unwrap();
    let start = order.iter().position(|l| l == "opening.png").unwrap();
    assert!(start < before_end);
    // every slide of the notes is still there between the two
    assert!(before_end - start > 2, "{order:?}");
}

fn movie(name: &str) -> Vec<u8> {
    fs::read(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../versevision-pp/tests/fixtures/mov")
            .join(name),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn movies_dropped_as_mov_reach_propresenter_as_mp4() {
    let h = Harness::new("new");
    let router = h.router();
    let job = plan_drop(
        &router,
        "mode=new&version=NIV&library=Verses",
        &[
            ("notes.txt", NOTES.as_bytes().to_vec()),
            ("Clips/Welcome.MOV", movie("h264-aac.mov")),
            ("Clips/Phone clip.mov", movie("apple-hevc-aac.mov")),
            ("Clips/Ready.mp4", movie("already.mp4")),
            ("Clips/Broken.mov", movie("h264-aac.mov")[..300].to_vec()),
        ],
    )
    .await;
    let r = &job["result"];
    let items = r["graphics"]["items"].as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        ["Phone clip.mp4", "Ready.mp4", "Welcome.mp4"],
        "{names:?}"
    );
    let note = |name: &str| {
        items.iter().find(|i| i["name"] == name).unwrap()["note"]
            .as_str()
            .map(str::to_string)
    };
    assert!(note("Welcome.mp4")
        .unwrap()
        .contains("Converted from MOV to MP4"));
    assert!(note("Phone clip.mp4")
        .unwrap()
        .contains("Converted from MOV to MP4"));
    assert_eq!(note("Ready.mp4"), None, "an MP4 is used as it is");
    assert!(items
        .iter()
        .all(|i| i["kind"] == "video" && i["seconds"].as_f64().unwrap() > 0.5));
    let skipped = r["graphics"]["skipped"].as_array().unwrap();
    assert_eq!(skipped.len(), 1, "{skipped:?}");
    assert_eq!(skipped[0]["name"], "Clips/Broken.mov");
    assert!(
        skipped[0]["reason"]
            .as_str()
            .unwrap()
            .contains("Broken.mov"),
        "{skipped:?}"
    );

    let done = apply(&router, &job, json!({})).await;
    assert_eq!(done["verified"], true, "{done}");
    let media = h.root.path().join("Media/Assets");
    let mut copies: Vec<String> = fs::read_dir(&media)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    copies.sort();
    assert_eq!(
        copies,
        ["Phone clip.mp4", "Ready.mp4", "Welcome.mp4"],
        "no .mov reaches ProPresenter"
    );
    for copy in &copies {
        let bytes = fs::read(media.join(copy)).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp", "{copy}");
        assert_ne!(&bytes[8..12], b"qt  ", "{copy}");
    }
    let file = h.root.path().join(format!(
        "Libraries/Verses/{}.pro",
        done["presentation_name"].as_str().unwrap()
    ));
    let shown = labelled_order(&file);
    for copy in &copies {
        assert!(
            shown.iter().any(|l| l == copy),
            "{copy} not on a slide: {shown:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_prores_movie_is_converted_when_this_computer_can_and_left_out_with_the_reason_when_not()
{
    let h = Harness::new("new");
    let router = h.router();
    let files = [
        ("Intro/opening.mov", movie("prores.mov")),
        ("Intro/closing.png", png(1920, 1080, 4)),
    ];
    let job = plan_drop(&router, "mode=new&library=Verses", &files).await;
    let items = job["result"]["graphics"]["items"].as_array().unwrap();
    let skipped = job["result"]["graphics"]["skipped"].as_array().unwrap();
    if versevision_pp::mov::can_encode() {
        let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["closing.png", "opening.mp4"], "{names:?}");
        assert!(items[1]["note"].as_str().unwrap().contains("re-encoded"));
        assert!(skipped.is_empty(), "{skipped:?}");
        let ids: Vec<u64> = items.iter().map(|i| i["id"].as_u64().unwrap()).collect();
        assert_eq!(ids, [0, 1], "ids follow the show order");
    } else {
        assert_eq!(items.len(), 1);
        assert_eq!(skipped.len(), 1, "{skipped:?}");
        let why = skipped[0]["reason"].as_str().unwrap();
        assert!(
            why.contains("opening.mov") && why.contains("converter"),
            "{why}"
        );
    }
    // a drop of nothing but that movie says why when it cannot be converted, and never hangs
    let alone = try_plan_drop(
        &router,
        "mode=new&library=Verses",
        &[("opening.mov", movie("prores.mov"))],
    )
    .await;
    if versevision_pp::mov::can_encode() {
        assert_eq!(alone["state"], "done", "{alone}");
        assert_eq!(alone["result"]["title"], "opening");
    } else {
        assert_eq!(alone["state"], "error", "{alone}");
        assert!(
            alone["error"].as_str().unwrap().contains("converter"),
            "{alone}"
        );
    }
}
