//! The picture pipeline: formats, limits, the EXIF orientation, SVG, the preview and the crop.

use image::{ImageEncoder, Rgba, RgbaImage};
use protocol::PictureCrop;

use super::pipeline::{
    self, PictureFormat, Square, clamp_square, decode_download, prepare, render_crop,
};
use crate::error::CoreResult;

fn code<T>(result: CoreResult<T>) -> String {
    result
        .err()
        .map(|e| e.code())
        .unwrap_or_else(|| "ok".into())
}

fn rgb(width: u32, height: u32) -> Vec<u8> {
    (0..width * height)
        .flat_map(|i| [(i % 251) as u8, 120, 40])
        .collect()
}

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            &rgb(width, height),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}

/// A JPEG of `width` by `height` as stored, with the EXIF orientation `orientation` (6: turn 90°
/// clockwise to show).
fn jpeg(width: u32, height: u32, orientation: Option<u16>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut encoder = image::codecs::jpeg::JpegEncoder::new(&mut out);
    if let Some(orientation) = orientation {
        let [hi, lo] = orientation.to_be_bytes();
        // A big-endian TIFF header and one IFD with the Orientation tag (0x0112, SHORT).
        let exif = vec![
            b'M', b'M', 0, 42, 0, 0, 0, 8, 0, 1, 0x01, 0x12, 0, 3, 0, 0, 0, 1, hi, lo, 0, 0, 0, 0,
            0, 0,
        ];
        encoder.set_exif_metadata(exif).unwrap();
    }
    encoder
        .write_image(
            &rgb(width, height),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}

fn webp(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut out)
        .write_image(
            &rgb(width, height),
            width,
            height,
            image::ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}

fn svg(width: u32, height: u32, body: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{body}</svg>"#
    )
}

fn decode_preview(preview: &str) -> RgbaImage {
    use base64::Engine;
    let data = preview
        .strip_prefix("data:image/png;base64,")
        .expect("a PNG data URL");
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .unwrap();
    assert_eq!(PictureFormat::sniff(&bytes), Some(PictureFormat::Png));
    image::load_from_memory(&bytes).unwrap().into_rgba8()
}

fn crop(x: u32, y: u32, size: u32) -> PictureCrop {
    PictureCrop { x, y, size }
}

#[test]
fn every_format_gives_its_size_and_a_png_preview() {
    for (bytes, format) in [
        (png(40, 30), PictureFormat::Png),
        (jpeg(40, 30, None), PictureFormat::Jpeg),
        (webp(40, 30), PictureFormat::Webp),
        (svg(40, 30, "").into_bytes(), PictureFormat::Svg),
    ] {
        let prepared = prepare(&bytes).unwrap();
        assert_eq!(prepared.format, format);
        assert_eq!((prepared.width, prepared.height), (40, 30), "{format:?}");
        assert!(!prepared.preview.contains("<svg"));
        let preview = decode_preview(&prepared.preview);
        if format == PictureFormat::Svg {
            // Drawn at the preview size, larger than its own.
            assert_eq!(preview.dimensions(), (1024, 768));
        } else {
            assert_eq!(preview.dimensions(), (40, 30));
        }
    }
}

#[test]
fn an_exif_rotated_jpeg_swaps_its_width_and_height() {
    let bytes = jpeg(40, 20, Some(6));
    let prepared = prepare(&bytes).unwrap();
    assert_eq!((prepared.width, prepared.height), (20, 40));
    assert_eq!(decode_preview(&prepared.preview).dimensions(), (20, 40));
    // Not rotated: as stored.
    let plain = prepare(&jpeg(40, 20, Some(1))).unwrap();
    assert_eq!((plain.width, plain.height), (40, 20));
}

#[test]
fn the_preview_is_at_most_1024_on_the_longer_side() {
    let prepared = prepare(&png(2048, 1000)).unwrap();
    assert_eq!((prepared.width, prepared.height), (2048, 1000));
    assert_eq!(decode_preview(&prepared.preview).dimensions(), (1024, 500));
    let prepared = prepare(svg(10, 4000, "").as_bytes()).unwrap();
    assert_eq!((prepared.width, prepared.height), (10, 4000));
    let preview = decode_preview(&prepared.preview);
    assert_eq!(preview.dimensions(), (3, 1024));
}

#[test]
fn sizes_and_formats_that_are_refused() {
    // Over 10 MiB, whatever it is.
    let mut big = png(1, 1);
    big.resize(10 * 1024 * 1024 + 1, 0);
    assert_eq!(code(prepare(&big)), "pictures.too_large");
    // An SVG over 1 MiB.
    let padding = " ".repeat(1024 * 1024);
    let large_svg = svg(10, 10, &padding);
    assert_eq!(code(prepare(large_svg.as_bytes())), "pictures.too_large");
    // Sides of 0 or over 8192, read from the header.
    assert_eq!(code(prepare(&png(9000, 1))), "pictures.invalid");
    assert_eq!(code(prepare(&jpeg(1, 9000, None))), "pictures.invalid");
    assert_eq!(code(prepare(svg(0, 10, "").as_bytes())), "pictures.invalid");
    assert_eq!(
        code(prepare(svg(9000, 10, "").as_bytes())),
        "pictures.invalid"
    );
    // A PNG header that declares 0 pixels.
    let mut zero = png(1, 1);
    zero[16..20].copy_from_slice(&0u32.to_be_bytes());
    assert_eq!(code(prepare(&zero)), "pictures.invalid");
    // Wrong magic numbers and other formats.
    for bytes in [
        b"GIF89a\x01\x00\x01\x00".to_vec(),
        b"BM\x3a\x00\x00\x00\x00\x00".to_vec(),
        b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00".to_vec(),
        b"hello".to_vec(),
        b"<html><svg></svg></html>".to_vec(),
        b"<svgx/>".to_vec(),
        Vec::new(),
    ] {
        assert_eq!(code(prepare(&bytes)), "pictures.unsupported_type");
    }
    // The magic number of a PNG and nothing more.
    assert_eq!(
        code(prepare(b"\x89PNG\r\n\x1a\nbroken")),
        "pictures.invalid"
    );
}

#[test]
fn svg_is_found_after_a_bom_a_declaration_and_comments() {
    for text in [
        svg(5, 5, ""),
        format!("\u{feff}{}", svg(5, 5, "")),
        format!("<?xml version=\"1.0\"?>\n<!-- a -->\n  {}", svg(5, 5, "")),
    ] {
        assert_eq!(
            PictureFormat::sniff(text.as_bytes()),
            Some(PictureFormat::Svg)
        );
        assert!(prepare(text.as_bytes()).is_ok(), "{text}");
    }
    // A DOCTYPE is recognised as SVG, and refused by the checks.
    for text in [
        format!("<!DOCTYPE svg>{}", svg(5, 5, "")),
        format!(
            "<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY a \"b\">]>{}",
            svg(5, 5, "&a;")
        ),
    ] {
        assert_eq!(
            PictureFormat::sniff(text.as_bytes()),
            Some(PictureFormat::Svg)
        );
        assert_eq!(code(prepare(text.as_bytes())), "pictures.invalid", "{text}");
    }
}

#[test]
fn svg_checks_refuse_hostile_files() {
    let deep = {
        let mut body = "<g>".repeat(70);
        body.push_str(&"</g>".repeat(70));
        svg(10, 10, &body)
    };
    let many = svg(10, 10, &"<rect/>".repeat(10_001));
    let cycle = svg(10, 10, r##"<g id="a"><use href="#a"/></g>"##);
    let mut bomb = String::from(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><defs><rect id="l0" width="1" height="1"/>"#,
    );
    for level in 1..=4 {
        bomb.push_str(&format!(r#"<g id="l{level}">"#));
        for _ in 0..20 {
            bomb.push_str(&format!(r##"<use href="#l{}"/>"##, level - 1));
        }
        bomb.push_str("</g>");
    }
    bomb.push_str(r##"</defs><use href="#l4"/></svg>"##);
    for text in [deep, many, cycle, bomb] {
        assert_eq!(code(prepare(text.as_bytes())), "pictures.invalid");
    }
}

#[test]
fn svg_external_and_data_images_are_not_loaded() {
    // The preview of an SVG that names an image is the same as one without.
    let plain = prepare(svg(10, 10, "").as_bytes()).unwrap().preview;
    for href in [
        "https://example.invalid/a.png",
        "file:///etc/passwd",
        "data:image/png;base64,iVBORw0KGgo=",
    ] {
        let text = svg(
            10,
            10,
            &format!(r#"<image href="{href}" width="10" height="10"/>"#),
        );
        assert_eq!(prepare(text.as_bytes()).unwrap().preview, plain, "{href}");
    }
}

#[test]
fn a_plain_svg_renders_at_its_intrinsic_size() {
    let text = svg(
        64,
        32,
        r#"<rect x="0" y="0" width="32" height="32" fill="red"/><rect x="32" y="0" width="32" height="32" fill="blue"/>"#,
    );
    let prepared = prepare(text.as_bytes()).unwrap();
    assert_eq!((prepared.width, prepared.height), (64, 32));
    // The right half of the image, as the picture: blue.
    let png = render_crop(text.as_bytes(), crop(32, 0, 32)).unwrap();
    let picture = image::load_from_memory(&png).unwrap().into_rgba8();
    assert_eq!(picture.dimensions(), (512, 512));
    assert_eq!(*picture.get_pixel(256, 256), Rgba([0, 0, 255, 255]));
}

#[test]
fn the_crop_is_clamped_as_the_web_ui_does() {
    let square = |x, y, size| Square { x, y, size };
    assert_eq!(
        clamp_square(crop(10, 20, 100), 300, 200),
        square(10, 20, 100)
    );
    // Moved back in.
    assert_eq!(
        clamp_square(crop(250, 150, 100), 300, 200),
        square(200, 100, 100)
    );
    // Shrunk to the shorter side.
    assert_eq!(clamp_square(crop(0, 0, 500), 300, 200), square(0, 0, 200));
    assert_eq!(
        clamp_square(crop(u32::MAX, u32::MAX, u32::MAX), 300, 200),
        square(100, 0, 200)
    );
    // At least 32, or the whole short side of a smaller image.
    assert_eq!(clamp_square(crop(0, 0, 1), 300, 200), square(0, 0, 32));
    assert_eq!(clamp_square(crop(0, 0, 0), 20, 10), square(0, 0, 10));
    assert_eq!(clamp_square(crop(5, 5, 1), 1, 1), square(0, 0, 1));
    assert_eq!(pipeline::min_size(20, 10), 10);
}

#[test]
fn render_crop_gives_512_by_512() {
    for bytes in [
        png(100, 60),
        jpeg(100, 60, Some(6)),
        webp(700, 900),
        svg(3, 5, "").into_bytes(),
    ] {
        let png = render_crop(&bytes, crop(10, 10, 50)).unwrap();
        let picture = image::load_from_memory(&png).unwrap();
        assert_eq!((picture.width(), picture.height()), (512, 512));
    }
}

#[test]
fn downloads_must_be_small_webp() {
    let good = webp(512, 512);
    assert_eq!(
        decode_download(Some("image/webp"), &good)
            .unwrap()
            .dimensions(),
        (512, 512)
    );
    assert!(decode_download(Some("Image/WebP; charset=x"), &good).is_ok());
    let bad = |content_type: Option<&str>, bytes: &[u8]| code(decode_download(content_type, bytes));
    assert_eq!(bad(Some("image/png"), &good), "cloud.bad_response");
    assert_eq!(bad(None, &good), "cloud.bad_response");
    assert_eq!(bad(Some("image/webp"), &png(10, 10)), "cloud.bad_response");
    assert_eq!(
        bad(Some("image/webp"), &webp(1025, 10)),
        "cloud.bad_response"
    );
    let mut big = good.clone();
    big.resize(pipeline::MAX_DOWNLOAD_BYTES + 1, 0);
    assert_eq!(bad(Some("image/webp"), &big), "cloud.bad_response");
    assert_eq!(
        bad(Some("image/webp"), b"RIFF\0\0\0\0WEBPxxxx"),
        "cloud.bad_response"
    );
}
