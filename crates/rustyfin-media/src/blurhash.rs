//! BlurHash (<https://blurha.sh>) of an image file, as Jellyfin computes for
//! every image: clients show it while the picture loads, and Finamp keys its
//! downloaded artwork by it (owner, 2026-12-13: Finamp said the server was
//! "not calculating blurhashes").

use std::f64::consts::PI;
use std::path::Path;

use crate::image_processing::base83;

/// Components across and down, as Jellyfin uses for most images.
const X: usize = 4;
const Y: usize = 3;
/// The picture is shrunk to at most this many pixels a side first.
const SIDE: u32 = 64;

/// (blurhash, width, height) of the image file at `path`; `None` when it
/// cannot be read as an image. Blocking: call it off the async runtime.
pub fn of_file(path: &Path) -> Option<(String, u32, u32)> {
    let img = image::ImageReader::open(path)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let (w, h) = (img.width(), img.height());
    let small = img.thumbnail(SIDE, SIDE).to_rgb8();
    let pixels: Vec<[u8; 3]> = small.pixels().map(|p| p.0).collect();
    Some((
        encode(
            &pixels,
            small.width() as usize,
            small.height() as usize,
            X,
            Y,
        ),
        w,
        h,
    ))
}

fn to_linear(c: u8) -> f64 {
    let v = f64::from(c) / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

fn to_srgb(v: f64) -> u64 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 {
        v * 12.92 * 255.0 + 0.5
    } else {
        (1.055 * v.powf(1.0 / 2.4) - 0.055) * 255.0 + 0.5
    };
    s.floor() as u64
}

fn sign_pow(v: f64, e: f64) -> f64 {
    v.abs().powf(e).copysign(v)
}

/// BlurHash of `w` by `h` RGB `pixels`, with `cx` by `cy` components.
pub fn encode(pixels: &[[u8; 3]], w: usize, h: usize, cx: usize, cy: usize) -> String {
    let mut factors: Vec<[f64; 3]> = Vec::with_capacity(cx * cy);
    for j in 0..cy {
        for i in 0..cx {
            let norm = if i == 0 && j == 0 { 1.0 } else { 2.0 };
            let mut f = [0.0; 3];
            for y in 0..h {
                let cos_y = (PI * j as f64 * y as f64 / h as f64).cos();
                for x in 0..w {
                    let basis = norm * (PI * i as f64 * x as f64 / w as f64).cos() * cos_y;
                    let p = pixels[y * w + x];
                    for c in 0..3 {
                        f[c] += basis * to_linear(p[c]);
                    }
                }
            }
            let scale = 1.0 / (w * h).max(1) as f64;
            factors.push(f.map(|v| v * scale));
        }
    }
    let mut out = String::new();
    base83(&mut out, ((cx - 1) + (cy - 1) * 9) as u64, 1);
    let ac = &factors[1..];
    let max = if ac.is_empty() {
        base83(&mut out, 0, 1);
        1.0
    } else {
        let actual = ac.iter().flatten().fold(0.0_f64, |m, v| m.max(v.abs()));
        let quantised = (actual * 166.0 - 0.5).floor().clamp(0.0, 82.0);
        base83(&mut out, quantised as u64, 1);
        (quantised + 1.0) / 166.0
    };
    let dc = factors[0];
    base83(
        &mut out,
        (to_srgb(dc[0]) << 16) + (to_srgb(dc[1]) << 8) + to_srgb(dc[2]),
        4,
    );
    for f in ac {
        let q = |v: f64| {
            (sign_pow(v / max, 0.5) * 9.0 + 9.5)
                .floor()
                .clamp(0.0, 18.0) as u64
        };
        base83(&mut out, q(f[0]) * 19 * 19 + q(f[1]) * 19 + q(f[2]), 2);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_colour_is_its_dc_alone() {
        // The placeholder's colour, one component: the hash it ships with.
        let px = vec![[0x30, 0x30, 0x38]; 16];
        assert_eq!(
            encode(&px, 4, 4, 1, 1),
            crate::image_processing::Placeholder::BLURHASH
        );
    }

    #[test]
    fn a_picture_has_the_jellyfin_length_and_differs_by_content() {
        let a: Vec<[u8; 3]> = (0..64 * 64)
            .map(|i| [(i % 64 * 4) as u8, 40, 200])
            .collect();
        let b: Vec<[u8; 3]> = (0..64 * 64)
            .map(|i| [200, (i / 64 * 4) as u8, 40])
            .collect();
        let (ha, hb) = (encode(&a, 64, 64, 4, 3), encode(&b, 64, 64, 4, 3));
        assert_eq!(ha.len(), 1 + 1 + 4 + 2 * 11);
        assert_ne!(ha, hb);
        assert!(ha.starts_with('L'), "4x3 components: {ha}");
    }

    #[test]
    fn a_real_file_is_read() {
        let dir = std::env::temp_dir().join(format!("rf-bh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cover.png");
        image::RgbImage::from_fn(300, 200, |x, _| image::Rgb([x as u8, 90, 120]))
            .save(&file)
            .unwrap();
        let (hash, w, h) = of_file(&file).unwrap();
        assert_eq!((w, h), (300, 200));
        assert_eq!(hash.len(), 28);
        assert_eq!(of_file(&dir.join("none.png")), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
