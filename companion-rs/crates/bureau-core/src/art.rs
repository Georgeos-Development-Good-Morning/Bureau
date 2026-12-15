//! Album art for the board, sent as a binary WebSocket frame, and its accent colour.
//!
//! The board is too slow to decode a JPEG comfortably, so the companion crops the cover square,
//! shrinks it and sends raw RGB565 (PROTOCOL.md "Binary frames"). The decode is the `image`
//! crate's; the shrinking is Pillow's algorithm, so the frame matches Python's.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};

pub const ART_SIZE: u16 = 200; // for boards that don't say how big they take
pub const ART_SIZE_LARGE: u16 = 352; // the Music page's artwork size
/// Most pixels decoded: 4000 x 4000. Streaming apps and browsers send 300 to 640 px, shops sell
/// 1400 to 3000, and a scan in a local file is the largest seen. A bigger one shows no cover.
pub const MAX_PIXELS: u64 = 16_000_000;
/// Longest side and widest aspect ratio taken: no real cover is 64:1 or over 16384 px on a side.
pub const MAX_SIDE: u32 = 16_384;
pub const MAX_ASPECT: u32 = 64;
pub const MAX_COVER_BYTES: usize = 16 << 20;

const ACCENT_SAMPLE: usize = 48;
const ACCENT_MIN_SAT: f64 = 0.35;
const ACCENT_MIN_VAL: f64 = 0.20;
const ACCENT_MIN_SHARE: f64 = 0.03;
const ACCENT_HUE_BINS: usize = 24;
const ACCENT_BACKGROUND: [u8; 3] = [0x12, 0x12, 0x12];
const ACCENT_MIN_CONTRAST: f64 = 3.0;
const ACCENT_FINAL_MIN_SAT: f64 = 0.30;

/// The cover size to send to a board whose `welcome` said `art_max` (None: it didn't). Never
/// more than the board says it takes: a frame is 8 + size² × 2 bytes.
pub fn size_for(art_max: Option<u32>) -> u16 {
    match art_max {
        Some(n) if n >= u32::from(ART_SIZE_LARGE) => ART_SIZE_LARGE,
        Some(n) if n < u32::from(ART_SIZE) => n.max(1) as u16, // at least one pixel
        _ => ART_SIZE,
    }
}

/// Header (`BA`, kind 1, format 1, width, height: little-endian) then the pixels.
pub fn frame(width: u16, height: u16, pixels: &[u8]) -> Vec<u8> {
    let mut f = Vec::with_capacity(8 + pixels.len());
    f.extend_from_slice(b"BA");
    f.extend_from_slice(&[1, 1]);
    f.extend_from_slice(&width.to_le_bytes());
    f.extend_from_slice(&height.to_le_bytes());
    f.extend_from_slice(pixels);
    f
}

/// Tells the board there is no cover for this track.
pub fn clear_frame() -> Vec<u8> {
    frame(0, 0, &[])
}

/// RGB bytes to a frame of little-endian RGB565 (high byte RRRRRGGG, low byte GGGBBBBB).
pub fn rgb565(width: u16, height: u16, rgb: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(rgb.len() / 3 * 2);
    for &[r, g, b] in rgb.as_chunks::<3>().0 {
        pixels.push(((g << 3) & 0xE0) | (b >> 3));
        pixels.push((r & 0xF8) | (g >> 5));
    }
    frame(width, height, &pixels)
}

// ---- Pillow's resampling (libImaging/Resample.c) ------------------------------------------

const PRECISION_BITS: u32 = 22;

fn bicubic(x: f64) -> f64 {
    let a = -0.5;
    let x = x.abs();
    if x < 1.0 {
        ((a + 2.0) * x - (a + 3.0)) * x * x + 1.0
    } else if x < 2.0 {
        (((x - 5.0) * x + 8.0) * x - 4.0) * a
    } else {
        0.0
    }
}

fn boxcar(x: f64) -> f64 {
    if x > -0.5 && x <= 0.5 { 1.0 } else { 0.0 }
}

struct Coeffs {
    first: Vec<usize>,
    k: Vec<Vec<i64>>,
}

fn coeffs(
    in_size: usize,
    in0: f64,
    in1: f64,
    out: usize,
    support: f64,
    filter: fn(f64) -> f64,
) -> Coeffs {
    let scale = (in1 - in0) / out as f64;
    let filterscale = scale.max(1.0);
    let support = support * filterscale;
    let ss = 1.0 / filterscale;
    let (mut first, mut k) = (Vec::with_capacity(out), Vec::with_capacity(out));
    for xx in 0..out {
        let center = in0 + (xx as f64 + 0.5) * scale;
        let xmin = ((center - support + 0.5) as i64).max(0);
        let xmax = ((center + support + 0.5) as i64).min(in_size as i64) - xmin;
        let mut w: Vec<f64> = (0..xmax.max(0))
            .map(|x| filter((x as f64 + xmin as f64 - center + 0.5) * ss))
            .collect();
        let total: f64 = w.iter().sum();
        if total != 0.0 {
            w.iter_mut().for_each(|v| *v /= total);
        }
        let one = f64::from(1u32 << PRECISION_BITS);
        k.push(
            w.iter()
                .map(|v| {
                    if *v < 0.0 {
                        (-0.5 + v * one) as i64
                    } else {
                        (0.5 + v * one) as i64
                    }
                })
                .collect(),
        );
        first.push(xmin as usize);
    }
    Coeffs { first, k }
}

fn clip8(v: i64) -> u8 {
    v.clamp(0, 255) as u8
}

/// The horizontal pass over source rows `rows` only (the ones the vertical pass reads), as
/// Pillow does: memory and time follow the crop window, not the whole source height.
fn pass_horizontal(
    src: &[u8],
    w: usize,
    rows: std::ops::Range<usize>,
    c: &Coeffs,
    out_w: usize,
) -> Vec<u8> {
    let n_rows = rows.len();
    let mut out = vec![0u8; out_w * n_rows * 3];
    for (oy, y) in rows.enumerate() {
        for x in 0..out_w {
            for ch in 0..3 {
                let mut sum = 1i64 << (PRECISION_BITS - 1);
                for (i, kv) in c.k[x].iter().enumerate() {
                    sum += i64::from(src[(y * w + c.first[x] + i) * 3 + ch]) * kv;
                }
                out[(oy * out_w + x) * 3 + ch] = clip8(sum >> PRECISION_BITS);
            }
        }
    }
    out
}

/// `src` holds the source rows from `row0` on (what `pass_horizontal` made).
fn pass_vertical(src: &[u8], w: usize, row0: usize, c: &Coeffs, out_h: usize) -> Vec<u8> {
    let mut out = vec![0u8; w * out_h * 3];
    for y in 0..out_h {
        for x in 0..w {
            for ch in 0..3 {
                let mut sum = 1i64 << (PRECISION_BITS - 1);
                for (i, kv) in c.k[y].iter().enumerate() {
                    sum += i64::from(src[((c.first[y] + i - row0) * w + x) * 3 + ch]) * kv;
                }
                out[(y * w + x) * 3 + ch] = clip8(sum >> PRECISION_BITS);
            }
        }
    }
    out
}

/// `Image.resize((out_w, out_h), BICUBIC or BOX, box=[x0, y0, x1, y1])` on interleaved RGB.
pub fn resample(
    src: &[u8],
    w: usize,
    h: usize,
    region: [f64; 4],
    out_w: usize,
    out_h: usize,
    bicubic_filter: bool,
) -> Vec<u8> {
    let (support, filter): (f64, fn(f64) -> f64) = if bicubic_filter {
        (2.0, bicubic)
    } else {
        (0.5, boxcar)
    };
    let horizontal = coeffs(w, region[0], region[2], out_w, support, filter);
    let vertical = coeffs(h, region[1], region[3], out_h, support, filter);
    let row0 = vertical.first.iter().copied().min().unwrap_or(0);
    let row1 = vertical
        .first
        .iter()
        .zip(&vertical.k)
        .map(|(f, k)| f + k.len())
        .max()
        .unwrap_or(0)
        .max(row0);
    let temp = pass_horizontal(src, w, row0..row1, &horizontal, out_w);
    pass_vertical(&temp, out_w, row0, &vertical, out_h)
}

/// The area `ImageOps.fit` crops to make a centred square.
pub fn fit_box(w: usize, h: usize) -> [f64; 4] {
    let (wf, hf) = (w as f64, h as f64);
    let (cw, ch) = if wf >= hf { (hf, hf) } else { (wf, wf) };
    let (left, top) = ((wf - cw) * 0.5, (hf - ch) * 0.5);
    [left, top, left + cw, top + ch]
}

// ---- accent colour (colorsys, ported) ------------------------------------------------------

fn rgb_to_hsv(r: f64, g: f64, b: f64) -> (f64, f64, f64) {
    let maxc = r.max(g).max(b);
    let minc = r.min(g).min(b);
    let range = maxc - minc;
    if minc == maxc {
        return (0.0, 0.0, maxc);
    }
    let s = range / maxc;
    let (rc, gc, bc) = ((maxc - r) / range, (maxc - g) / range, (maxc - b) / range);
    let h = if r == maxc {
        bc - gc
    } else if g == maxc {
        2.0 + rc - bc
    } else {
        4.0 + gc - rc
    };
    ((h / 6.0).rem_euclid(1.0), s, maxc)
}

fn hsv_to_rgb(h: f64, s: f64, v: f64) -> (f64, f64, f64) {
    if s == 0.0 {
        return (v, v, v);
    }
    let i = (h * 6.0) as i64;
    let f = h * 6.0 - i as f64;
    let (p, q, t) = (v * (1.0 - s), v * (1.0 - s * f), v * (1.0 - s * (1.0 - f)));
    match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    }
}

fn luminance(rgb: [u8; 3]) -> f64 {
    let lin = |c: u8| {
        let c = f64::from(c) / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

pub fn contrast(a: [u8; 3], b: [u8; 3]) -> f64 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

fn py_round(x: f64) -> u8 {
    x.round_ties_even().clamp(0.0, 255.0) as u8
}

/// The most prominent vivid hue in `pixels`, made bright enough for a dark UI; None if none.
pub fn pick_accent(pixels: &[[u8; 3]]) -> Option<[u8; 3]> {
    if pixels.is_empty() {
        return None;
    }
    let mut weight = [0.0f64; ACCENT_HUE_BINS];
    let mut sums = [[0.0f64; 3]; ACCENT_HUE_BINS];
    let mut counts = [0usize; ACCENT_HUE_BINS];
    for &[r, g, b] in pixels {
        let (h, s, v) = rgb_to_hsv(
            f64::from(r) / 255.0,
            f64::from(g) / 255.0,
            f64::from(b) / 255.0,
        );
        if s < ACCENT_MIN_SAT || v < ACCENT_MIN_VAL {
            continue;
        }
        let i = (h * ACCENT_HUE_BINS as f64) as usize % ACCENT_HUE_BINS;
        let w = s * v; // vivid, bright pixels count for more than muddy ones
        weight[i] += w;
        counts[i] += 1;
        sums[i][0] += f64::from(r) * w;
        sums[i][1] += f64::from(g) * w;
        sums[i][2] += f64::from(b) * w;
    }
    let mut best = 0;
    for i in 1..ACCENT_HUE_BINS {
        if weight[i] > weight[best] {
            best = i;
        }
    }
    if (counts[best] as f64) < ACCENT_MIN_SHARE * pixels.len() as f64 {
        return None;
    }
    let w = weight[best];
    let (h, s, v) = rgb_to_hsv(
        sums[best][0] / w / 255.0,
        sums[best][1] / w / 255.0,
        sums[best][2] / w / 255.0,
    );
    // Bright and saturated enough to work as an accent: lift the value first, then mix in
    // white a step at a time while it is still too dark (deep blues are).
    let (s, v) = (s.max(0.45), v.max(0.75));
    let (r, g, b) = hsv_to_rgb(h, s, v);
    let mut rgb = [
        py_round(r * 255.0),
        py_round(g * 255.0),
        py_round(b * 255.0),
    ];
    for _ in 0..20 {
        if contrast(rgb, ACCENT_BACKGROUND) >= ACCENT_MIN_CONTRAST {
            break;
        }
        rgb = rgb.map(|c| py_round(f64::from(c) + (255.0 - f64::from(c)) * 0.1));
    }
    if contrast(rgb, ACCENT_BACKGROUND) < ACCENT_MIN_CONTRAST {
        return None;
    }
    let sat = rgb_to_hsv(
        f64::from(rgb[0]) / 255.0,
        f64::from(rgb[1]) / 255.0,
        f64::from(rgb[2]) / 255.0,
    )
    .1;
    (sat >= ACCENT_FINAL_MIN_SAT).then_some(rgb)
}

pub fn hex_colour(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

// ---- the cover pipeline ----------------------------------------------------------------

pub struct Processed {
    pub frame: Option<Vec<u8>>,
    pub accent: Option<String>,
}

/// Why a cover is refused from its header alone, before any pixel is decoded or allocated.
#[derive(Debug, PartialEq, Eq)]
enum Refusal {
    /// More bytes than `MAX_COVER_BYTES`.
    TooLarge,
    /// Not an image, or not one of the cover formats.
    NotACover,
    /// The header claims more than `MAX_PIXELS` (a "decompression bomb").
    TooManyPixels,
    /// A side of 0 or over `MAX_SIDE`, or an aspect ratio over `MAX_ASPECT`: a thin strip.
    Shape,
}

/// Reads the header and applies every limit that needs no pixels. The decoder it returns has
/// decoded nothing yet.
fn open(bytes: &[u8]) -> Result<(impl ImageDecoder + '_, u32, u32), Refusal> {
    if bytes.len() > MAX_COVER_BYTES {
        return Err(Refusal::TooLarge);
    }
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| Refusal::NotACover)?;
    // Only the common cover formats go through a decoder.
    if !matches!(
        reader.format(),
        Some(
            ImageFormat::Jpeg
                | ImageFormat::Png
                | ImageFormat::WebP
                | ImageFormat::Gif
                | ImageFormat::Bmp
                | ImageFormat::Tiff
        )
    ) {
        return Err(Refusal::NotACover);
    }
    let decoder = reader.into_decoder().map_err(|_| Refusal::NotACover)?;
    let (w, h) = decoder.dimensions();
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Refusal::TooManyPixels); // don't decode it
    }
    if w == 0 || h == 0 || w.max(h) > MAX_SIDE || w.max(h) / w.min(h) > MAX_ASPECT {
        return Err(Refusal::Shape); // a thin strip is no cover (and Python has no such rule: see MAX_SIDE)
    }
    Ok((decoder, w, h))
}

/// How many pixels a decode of this cover would cost, from its header; None for one we refuse.
pub fn pixels(bytes: &[u8]) -> Option<u64> {
    let (_, w, h) = open(bytes).ok()?;
    Some(u64::from(w) * u64::from(h))
}

fn decode(bytes: &[u8]) -> Option<(Vec<u8>, usize, usize)> {
    let (mut decoder, w, h) = open(bytes).ok()?;
    let mut limits = Limits::default();
    limits.max_alloc = Some(256 << 20);
    decoder.set_limits(limits).ok()?;
    let rgb = DynamicImage::from_decoder(decoder).ok()?.to_rgb8();
    Some((rgb.into_raw(), w as usize, h as usize))
}

/// A JPEG/PNG/... cover to (frame, accent "#RRGGBB"). Decodes the image once. Nothing for
/// what isn't an image we take.
///
/// Bounds, because the bytes come from whatever app is playing: at most `MAX_COVER_BYTES`
/// (16 MiB) of input; a header that claims more than `MAX_PIXELS` (16 Mpx, so 64 MB of RGBA
/// at most) is refused before any pixel is decoded; the decoder may allocate at most 256 MiB;
/// a side over 16384 px or an aspect ratio over 64:1 is refused too; the resize reads only the rows of the crop window, so its memory is proportional to the output size and the crop (at most 352 x 352 output). Time is
/// the decode of at most 16 Mpx (about a second), run on the feed's own thread.
pub fn process(image: &[u8], size: u16, want_frame: bool) -> Processed {
    let Some((rgb, w, h)) = decode(image) else {
        return Processed {
            frame: None,
            accent: None,
        };
    };
    let s = usize::from(size);
    let square = resample(&rgb, w, h, fit_box(w, h), s, s, true);
    let frame = want_frame.then(|| rgb565(size, size, &square));
    let small = resample(
        &square,
        s,
        s,
        [0.0, 0.0, s as f64, s as f64],
        ACCENT_SAMPLE,
        ACCENT_SAMPLE,
        false,
    );
    let pixels: Vec<[u8; 3]> = small.as_chunks::<3>().0.to_vec();
    Processed {
        frame,
        accent: pick_accent(&pixels).map(hex_colour),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_follows_what_the_board_takes() {
        assert_eq!(size_for(None), 200);
        assert_eq!(size_for(Some(240)), 200);
        assert_eq!(size_for(Some(352)), 352);
        assert_eq!(size_for(Some(1000)), 352);
        assert_eq!(size_for(Some(199)), 199);
        assert_eq!(size_for(Some(100)), 100, "never more than the board takes");
        assert_eq!(size_for(Some(0)), 1);
    }

    #[test]
    fn frames_have_the_documented_header() {
        let f = frame(2, 3, &[9; 12]);
        assert_eq!(&f[..8], &[b'B', b'A', 1, 1, 2, 0, 3, 0]);
        assert_eq!(f.len(), 8 + 12);
        assert_eq!(clear_frame(), vec![b'B', b'A', 1, 1, 0, 0, 0, 0]);
    }

    #[test]
    fn primaries_pack_little_endian_rgb565() {
        let f = rgb565(2, 2, &[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255]);
        assert_eq!(&f[8..], &[0x00, 0xF8, 0xE0, 0x07, 0x1F, 0x00, 0xFF, 0xFF]);
    }

    #[test]
    fn resampling_to_the_same_size_changes_nothing() {
        let src: Vec<u8> = (0..4 * 4 * 3).map(|i| (i * 5 % 256) as u8).collect();
        assert_eq!(resample(&src, 4, 4, [0.0, 0.0, 4.0, 4.0], 4, 4, true), src);
    }

    #[test]
    fn a_flat_colour_stays_flat_whatever_the_scale() {
        let src = vec![77u8; 10 * 6 * 3];
        let out = resample(&src, 10, 6, fit_box(10, 6), 5, 5, true);
        assert!(out.iter().all(|&v| v == 77));
    }

    #[test]
    fn the_crop_is_centred_and_square() {
        assert_eq!(fit_box(500, 300), [100.0, 0.0, 400.0, 300.0]);
        assert_eq!(fit_box(300, 500), [0.0, 100.0, 300.0, 400.0]);
        assert_eq!(fit_box(10, 10), [0.0, 0.0, 10.0, 10.0]);
    }

    #[test]
    fn grey_and_empty_have_no_accent_and_red_has() {
        assert_eq!(pick_accent(&[]), None);
        assert_eq!(pick_accent(&[[128, 128, 128]; 100]), None);
        let a = pick_accent(&[[220, 30, 40]; 100]).expect("a vivid colour");
        assert!(contrast(a, ACCENT_BACKGROUND) >= ACCENT_MIN_CONTRAST);
        assert_eq!(hex_colour([0x1E, 0xBF, 0x57]), "#1EBF57");
    }

    fn png_of(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 40, 60]));
        img.write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    /// What matters is that the refusal comes from the header (`open`), before the decoder has
    /// decoded or allocated anything: that is checked by kind, not by the clock.
    #[test]
    fn a_thin_strip_is_refused_from_its_header_before_any_decoding() {
        let started = std::time::Instant::now();
        for strip in [png_of(1, 3_000_000), png_of(3_000_000, 1)] {
            assert!(strip.len() < MAX_COVER_BYTES, "{} bytes", strip.len());
            assert_eq!(open(&strip).err(), Some(Refusal::Shape));
            assert!(decode(&strip).is_none());
            let p = process(&strip, 352, true);
            assert!(p.frame.is_none() && p.accent.is_none());
        }
        // A generous secondary bound, only to catch a decode that runs away on a busy machine.
        assert!(started.elapsed().as_secs() < 30);
    }

    #[test]
    fn side_and_aspect_limits_have_an_edge() {
        assert!(decode(&png_of(64, 1)).is_some(), "64:1 is allowed");
        assert!(decode(&png_of(65, 1)).is_none(), "65:1 is not");
        assert!(decode(&png_of(1, 65)).is_none());
        assert!(decode(&png_of(100, 100)).is_some());
    }

    #[test]
    fn resampling_a_tall_source_reads_only_the_crop_window() {
        // 10 x 4000 source, crop a centred square: the result equals the same crop made of
        // just the window's rows (so rows outside it were never needed).
        let (w, h) = (10usize, 4000usize);
        let src: Vec<u8> = (0..w * h * 3).map(|i| (i * 7 % 251) as u8).collect();
        let b = fit_box(w, h);
        let full = resample(&src, w, h, b, 5, 5, true);
        let (r0, r1) = (1900usize, 2110usize); // window plus filter support
        let part = &src[r0 * w * 3..r1 * w * 3];
        let sub = resample(
            part,
            w,
            r1 - r0,
            [b[0], b[1] - r0 as f64, b[2], b[3] - r0 as f64],
            5,
            5,
            true,
        );
        assert_eq!(full, sub);
    }
}
