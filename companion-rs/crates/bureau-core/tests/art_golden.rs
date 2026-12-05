//! **golden**: the Rust album-art code against what Pillow and the Python art.py produced. The
//! recordings are frozen data: the script that made them (`record.py`) was deleted with the
//! Python companion in M4 step 7 (recorded from companion 0.1.0, git history before that commit).

use bureau_core::art::{self, process};
use bureau_core::testing::golden_dir;
use serde_json::Value;

fn json(name: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(golden_dir().join(name)).unwrap()).unwrap()
}
fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}
fn sha(bytes: &[u8]) -> String {
    ring::digest::digest(&ring::digest::SHA256, bytes)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn rgb565_packing_is_byte_exact() {
    for case in json("pack.json").as_array().unwrap() {
        let n = case["size"].as_u64().unwrap() as u16;
        let got = art::rgb565(n, n, &unhex(case["rgb"].as_str().unwrap()));
        assert_eq!(got, unhex(case["frame"].as_str().unwrap()), "size {n}");
    }
}

#[test]
fn the_accent_colour_is_exact_for_the_same_pixels() {
    for case in json("accent_pixels.json").as_array().unwrap() {
        let raw = unhex(case["pixels"].as_str().unwrap());
        let pixels: Vec<[u8; 3]> = raw.as_chunks::<3>().0.to_vec();
        let got = art::pick_accent(&pixels).map(art::hex_colour);
        assert_eq!(got.as_deref(), case["accent"].as_str(), "{}", case["name"]);
    }
}

#[test]
fn png_covers_match_pillow_byte_for_byte() {
    let mut checked = 0;
    for e in json("art/expected.json").as_array().unwrap() {
        let file = e["file"].as_str().unwrap();
        if !file.ends_with(".png") {
            continue;
        }
        let image = std::fs::read(golden_dir().join("art/covers").join(file)).unwrap();
        for size in [64u16, 200, 352] {
            let got = process(&image, size, true);
            let frame = got.frame.expect("a frame");
            assert_eq!(
                sha(&frame),
                e["sha256"][size.to_string()].as_str().unwrap(),
                "{file} at {size}"
            );
        }
        assert_eq!(
            process(&image, art::ART_SIZE, false).accent.as_deref(),
            e["accent"].as_str(),
            "{file}"
        );
        checked += 1;
    }
    assert!(checked >= 5, "{checked}");
}

/// RGB565 pixels as (r5, g6, b5).
fn channels(frame: &[u8]) -> Vec<[i32; 3]> {
    frame[8..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&p| {
            let v = i32::from(u16::from_le_bytes(p));
            [v >> 11, (v >> 5) & 0x3F, v & 0x1F]
        })
        .collect()
}

/// The JPEG decoders differ by a level or two, so the frame is only close, not identical. Both
/// sizes the board can be sent are checked (352 and 200), against Pillow's frames.
#[test]
fn a_jpeg_cover_is_close_to_pillows() {
    let e = json("art/expected.json")
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["file"] == "bars.jpg")
        .cloned()
        .unwrap();
    let image = std::fs::read(golden_dir().join("art/covers/bars.jpg")).unwrap();
    for (size, key) in [(352u16, "frame"), (200, "frame_200")] {
        let want = std::fs::read(golden_dir().join("art").join(e[key].as_str().unwrap())).unwrap();
        let got = process(&image, size, true);
        let (a, b) = (channels(got.frame.as_ref().unwrap()), channels(&want));
        assert_eq!(a.len(), b.len(), "size {size}");
        let diffs: Vec<i32> = a
            .iter()
            .zip(&b)
            .flat_map(|(x, y)| (0..3).map(move |i| (x[i] - y[i]).abs()))
            .collect();
        let mean = diffs.iter().sum::<i32>() as f64 / diffs.len() as f64;
        assert!(
            mean <= 0.75 && *diffs.iter().max().unwrap() <= 3,
            "size {size}: mean {mean}, max {:?}",
            diffs.iter().max()
        );
        // The colour is only close, too.
        let close = |x: &str, y: &str| {
            let p = |s: &str| {
                (1..7)
                    .step_by(2)
                    .map(|i| i32::from_str_radix(&s[i..i + 2], 16).unwrap())
                    .collect::<Vec<_>>()
            };
            p(x).iter().zip(p(y)).all(|(a, b)| (a - b).abs() <= 12)
        };
        match (got.accent.as_deref(), e["accent"].as_str()) {
            (None, None) => {}
            (Some(x), Some(y)) => assert!(close(x, y), "size {size}: {x} vs {y}"),
            other => panic!("accent differs: {other:?}"),
        }
    }
}

/// A flat-colour 6000 x 6000 grey PNG: 36 Mpx, over the 25 Mpx limit, yet small as a file (a
/// real decode would allocate 36 MB and succeed, so only the size check can refuse it).
#[test]
fn a_decode_bomb_is_refused_before_it_is_decoded() {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ExtendedColorType, ImageEncoder};
    let pixels = vec![0u8; 6000 * 6000];
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
        .write_image(&pixels, 6000, 6000, ExtendedColorType::L8)
        .unwrap();
    drop(pixels);
    assert!(png.len() < art::MAX_COVER_BYTES, "{} bytes", png.len());
    let started = std::time::Instant::now();
    let p = process(&png, 200, true);
    assert!(p.frame.is_none() && p.accent.is_none());
    assert!(
        started.elapsed() < std::time::Duration::from_secs(2),
        "refused without decoding"
    );
}

#[test]
fn an_input_over_the_byte_limit_is_refused() {
    // A valid PNG followed by padding: it decodes fine unless the size limit stops it first.
    let mut image = std::fs::read(golden_dir().join("art/covers/alpha.png")).unwrap();
    assert!(process(&image, 64, true).frame.is_some());
    image.resize(art::MAX_COVER_BYTES + 1, 0);
    let p = process(&image, 64, true);
    assert!(p.frame.is_none() && p.accent.is_none());
}

#[test]
fn what_is_not_a_cover_gives_nothing() {
    for junk in [&b""[..], b"not an image", &[0u8; 64]] {
        let p = process(junk, 200, true);
        assert!(p.frame.is_none() && p.accent.is_none());
    }
}
