//! Port of upstream `test/ocr/frame.test.js`: ROI resolution and RGB cropping
//! of the frames handed to the OCR engine.

use std::io::Cursor;

use dbd_detector::{PixelRect, RgbaFrame, Roi, crop_rect};

const SIZES: [(u32, u32); 8] = [
    (1366, 768),
    (1366, 705),
    (1858, 1046),
    (1002, 601),
    (1920, 1080),
    (3840, 2160),
    (7, 5),
    (7680, 4320),
];

const MAP_NAME: Roi = Roi::new(0.0, 0.65, 0.85, 0.30);
const ENDGAME: Roi = Roi::new(0.75, 0.90, 1.0 - 0.75, 1.0 - 0.90);
const ENDGAME_IMPLICIT: Roi = Roi {
    x: 0.75,
    y: 0.90,
    width: None,
    height: None,
};
const LOBBY: Roi = Roi::new(0.85, 0.0, 1.0 - 0.85, 0.45);
const ROIS: [(&str, Roi); 4] = [
    ("map name", MAP_NAME),
    ("endgame", ENDGAME),
    ("endgame (implicit size)", ENDGAME_IMPLICIT),
    ("lobby", LOBBY),
];

fn rect(left: u32, top: u32, width: u32, height: u32) -> PixelRect {
    PixelRect {
        left,
        top,
        width,
        height,
    }
}

#[test]
fn crop_rectangles_always_lie_inside_the_frame() {
    for (w, h) in SIZES {
        for (name, roi) in ROIS {
            let r = crop_rect(w, h, roi);
            assert!(r.width >= 1 && r.height >= 1, "{name} {w}x{h}: {r:?}");
            assert!(r.left + r.width <= w && r.top + r.height <= h, "{name} {w}x{h}: {r:?}");
        }
    }
}

#[test]
fn crop_rectangles_match_the_upstream_arithmetic() {
    let golden = [
        (
            (1366, 768),
            rect(0, 499, 1161, 230),
            rect(1024, 691, 342, 77),
            rect(1161, 0, 205, 346),
        ),
        (
            (1366, 705),
            rect(0, 458, 1161, 212),
            rect(1024, 634, 342, 70),
            rect(1161, 0, 205, 317),
        ),
        (
            (1858, 1046),
            rect(0, 679, 1579, 314),
            rect(1393, 941, 465, 105),
            rect(1579, 0, 279, 471),
        ),
        (
            (1002, 601),
            rect(0, 390, 852, 180),
            rect(751, 540, 251, 60),
            rect(851, 0, 150, 270),
        ),
        (
            (1920, 1080),
            rect(0, 702, 1632, 324),
            rect(1440, 972, 480, 108),
            rect(1632, 0, 288, 486),
        ),
        (
            (3840, 2160),
            rect(0, 1404, 3264, 648),
            rect(2880, 1944, 960, 216),
            rect(3264, 0, 576, 972),
        ),
        ((7, 5), rect(0, 3, 6, 2), rect(5, 4, 2, 1), rect(5, 0, 1, 2)),
        (
            (7680, 4320),
            rect(0, 2808, 6528, 1296),
            rect(5760, 3888, 1920, 432),
            rect(6528, 0, 1152, 1944),
        ),
    ];
    for ((w, h), map, endgame, lobby) in golden {
        assert_eq!(crop_rect(w, h, MAP_NAME), map, "map name {w}x{h}");
        assert_eq!(crop_rect(w, h, ENDGAME), endgame, "endgame {w}x{h}");
        assert_eq!(crop_rect(w, h, ENDGAME_IMPLICIT), endgame, "endgame implicit {w}x{h}");
        assert_eq!(crop_rect(w, h, LOBBY), lobby, "lobby {w}x{h}");
    }
}

#[test]
fn the_1366x768_endgame_corner_is_the_known_good_rectangle() {
    assert_eq!(crop_rect(1366, 768, ENDGAME), rect(1024, 691, 342, 77));
}

/// Every crop of a raw capture and of the same frame decoded from PNG is an
/// RGB buffer of the expected size (alpha dropped).
#[test]
fn raw_and_encoded_frames_crop_alike() {
    for (w, h) in SIZES.into_iter().filter(|&(w, _)| w <= 3840) {
        let raw = RgbaFrame::new(w, h, vec![128u8; (w * h * 4) as usize]).unwrap();
        let mut png = Vec::new();
        image::RgbaImage::from_raw(w, h, raw.data().to_vec())
            .unwrap()
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let decoded = image::load_from_memory(&png).unwrap().to_rgba8();
        let encoded = RgbaFrame::new(w, h, decoded.into_raw()).unwrap();
        for (name, roi) in ROIS {
            let r = crop_rect(w, h, roi);
            for frame in [&raw, &encoded] {
                let rgb = frame.crop_rgb(r);
                assert_eq!(rgb.len(), (r.width * r.height * 3) as usize, "{name} {w}x{h}");
                assert!(rgb.iter().all(|&v| v == 128), "{name} {w}x{h}");
            }
        }
    }
}
