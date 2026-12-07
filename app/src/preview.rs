//! Sample image the overlay shows while its settings are open, so every
//! change can be seen live without a real map.

use image::{Rgba, RgbaImage, imageops};

const SIZE: u32 = 900;
const ICON: &[u8] = include_bytes!("../icons/icon.png");

pub fn render() -> RgbaImage {
    let mut img = RgbaImage::new(SIZE, SIZE);
    let center = f64::from(SIZE) / 2.0;
    let radius = center * std::f64::consts::SQRT_2;
    let (inner, outer) = ([0x1d, 0x22, 0x2e], [0x0c, 0x0e, 0x14]);
    for (x, y, px) in img.enumerate_pixels_mut() {
        let d = (f64::from(x) - center).hypot(f64::from(y) - center) / radius;
        let mix = |a: u8, b: u8| (f64::from(a) + (f64::from(b) - f64::from(a)) * d).round() as u8;
        *px = Rgba([
            mix(inner[0], outer[0]),
            mix(inner[1], outer[1]),
            mix(inner[2], outer[2]),
            255,
        ]);
        if x % 30 == 15 && y % 30 == 15 {
            *px = Rgba([0x6f, 0x77, 0x7c, 255]);
        }
    }
    let red = Rgba([0xcc, 0x00, 0x00, 255]);
    for t in 0..3 {
        let (lo, hi) = (20 + t, SIZE - 21 - t);
        for i in lo..=hi {
            for (x, y) in [(i, lo), (i, hi), (lo, i), (hi, i)] {
                img.put_pixel(x, y, red);
            }
        }
    }
    if let Ok(icon) = image::load_from_memory(ICON) {
        let icon = icon.resize(520, 520, imageops::FilterType::CatmullRom).to_rgba8();
        let offset = i64::from((SIZE - icon.width()) / 2);
        imageops::overlay(&mut img, &icon, offset, offset);
    }
    img
}

#[cfg(test)]
mod tests {
    #[test]
    fn preview_is_square_and_framed() {
        let img = super::render();
        assert_eq!(img.dimensions(), (900, 900));
        assert_eq!(img.get_pixel(21, 450).0, [0xcc, 0, 0, 255]);
    }
}
