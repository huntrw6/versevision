//! Pictures and videos are files somebody dropped: whatever is in them, reading one must give an answer and never panic.

use versevision_pp::graphics::{image_is_whole, image_size, safe_file_name, Graphic, GraphicKind};

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn headers() -> Vec<Vec<u8>> {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([
        0, 0, 0, 8, 0, 0, 0, 8, 8, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, b'I', b'E', b'N', b'D', 0,
        0, 0, 0,
    ]);
    vec![
        png,
        b"\xff\xd8\xff\xe0\x00\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xc0\x00\x11\x08\x00\x10\x00\x10\x03\x01\x22\0\x02\x11\x01\x03\x11\x01\xff\xda\x00\x08\x01\x01\0\0?\0\x12\xff\xd9".to_vec(),
        b"GIF89a\x10\0\x10\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x10\0\x10\0\0\x02\x02D\x01\0;".to_vec(),
        b"BM\x3a\0\0\0\0\0\0\0\x36\0\0\0\x28\0\0\0\x10\0\0\0\x10\0\0\0\x01\0\x18\0\0\0\0\0\0\0\0\0".to_vec(),
        b"II*\0\x08\0\0\0\x03\0\0\x01\x04\0\x01\0\0\0\x10\0\0\0\x01\x01\x04\0\x01\0\0\0\x10\0\0\0\x1a\x01\x05\0\x01\0\0\0\x26\0\0\0\0\0\0\0".to_vec(),
        b"MM\0*\0\0\0\x08\0\x02\x01\0\0\x03\0\0\0\x01\0\x10\0\0\x01\x01\0\x03\0\0\0\x01\0\x10\0\0\0\0\0\0".to_vec(),
    ]
}

#[test]
fn whatever_a_picture_file_holds_reading_it_answers_without_panicking() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for original in headers() {
        assert!(
            image_size(&original).is_some(),
            "the sample must read: {:?}",
            &original[..8]
        );
        for len in 0..=original.len() {
            let cut = &original[..len];
            let _ = image_size(cut);
            let _ = image_is_whole(cut);
            let _ = Graphic::read(0, "a.png", GraphicKind::Image, cut.to_vec());
        }
        for _ in 0..4000 {
            let mut copy = original.clone();
            for _ in 0..(1 + rng.next() % 6) {
                let at = (rng.next() % copy.len() as u64) as usize;
                copy[at] = rng.next() as u8;
            }
            if rng.next().is_multiple_of(5) {
                copy.extend((0..(rng.next() % 64)).map(|_| rng.next() as u8));
            }
            let _ = image_size(&copy);
            let _ = image_is_whole(&copy);
            let _ = Graphic::read(0, "x.jpg", GraphicKind::Image, copy);
        }
    }
    // pure noise and edge sizes
    for len in [0usize, 1, 2, 3, 7, 8, 9, 11, 12, 13, 24, 100, 5000] {
        for _ in 0..200 {
            let noise: Vec<u8> = (0..len).map(|_| rng.next() as u8).collect();
            let _ = image_size(&noise);
            let _ = image_is_whole(&noise);
            let _ = Graphic::read(0, "n.png", GraphicKind::Image, noise.clone());
            let _ = Graphic::read(1, "n.mov", GraphicKind::Video, noise);
        }
    }
}

#[test]
fn any_file_name_becomes_a_safe_one() {
    let mut rng = Rng(42);
    let alphabet: Vec<char> = "ab.:/\\*?\"<>| \t\n\0日é✝…-_.png".chars().collect();
    for _ in 0..20_000 {
        let n = (rng.next() % 40) as usize;
        let name: String = (0..n)
            .map(|_| alphabet[(rng.next() % alphabet.len() as u64) as usize])
            .collect();
        let safe = safe_file_name(&name);
        assert!(
            !safe.is_empty() && safe.len() <= 210,
            "{name:?} -> {safe:?}"
        );
        assert!(
            !safe.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0', '\n', '\t']),
            "{name:?} -> {safe:?}"
        );
        assert!(
            !safe.starts_with('.') && safe != "." && safe != "..",
            "{name:?} -> {safe:?}"
        );
        if safe.contains('.') {
            assert_eq!(
                safe_file_name(&safe),
                safe,
                "cleaning twice changes it: {name:?} -> {safe:?}"
            );
        }
    }
}
