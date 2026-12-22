//! The picture of a chart that the page drew, made safe to save ([ADR 0099] § 5): the checks of its
//! bytes, a new encoding, and the file name that the save dialog offers. The shell opens the dialog
//! and writes the file.
//!
//! A script in the page can send any bytes here. So the result is never the bytes themselves: they
//! are decoded with the limits of the image pipeline, and the pixels are encoded as a new PNG. No
//! metadata and no data behind the image survives.
//!
//! [ADR 0099]: ../../../docs/decisions/0099-the-shared-chart-the-chart-palettes-and-the-chart-as-a-png.md

use super::days;
use crate::assets::decode::{self, Format};
use crate::error::{CoreError, CoreResult};

/// The largest picture that the page may send.
pub const MAX_CHART_IMAGE_BYTES: usize = 16 * 1024 * 1024;

/// Checks the bytes of a chart picture and returns it as a new PNG.
///
/// Blocking: call it from `spawn_blocking`. One call can take 256 MiB of memory (the limits of
/// [`decode`]), so the caller runs one at a time.
///
/// # Errors
///
/// - `validation.invalid` (field `image`) for more than [`MAX_CHART_IMAGE_BYTES`], or for bytes that
///   do not start as a PNG does
/// - `assets.invalid_image` for a damaged picture, or one with a side over
///   [`decode::MAX_DIMENSION`] pixels
pub fn clean_chart_image(bytes: &[u8]) -> CoreResult<Vec<u8>> {
    if bytes.len() > MAX_CHART_IMAGE_BYTES {
        return Err(CoreError::invalid_field(
            "image",
            format!(
                "The picture is larger than {} MiB",
                MAX_CHART_IMAGE_BYTES / (1024 * 1024)
            ),
        ));
    }
    if Format::sniff(bytes) != Some(Format::Png) {
        return Err(CoreError::invalid_field(
            "image",
            "The picture is not a PNG",
        ));
    }
    decode::encode_png(&decode::decode(bytes, &[Format::Png])?)
}

/// The file name that the save dialog offers: `gtt-playtime-<from>-to-<to>.png`. It is made from
/// the parsed dates, so no other text of the page can reach it.
///
/// # Errors
///
/// `validation.invalid` (field `from` or `to`) for a date that is not `YYYY-MM-DD`, or when `from`
/// is after `to`.
pub fn chart_file_name(from: &str, to: &str) -> CoreResult<String> {
    let from = days::parse_date("from", from)?;
    let to = days::parse_date("to", to)?;
    if from > to {
        return Err(CoreError::invalid_field(
            "from",
            "The first date is after the last date",
        ));
    }
    Ok(format!(
        "gtt-playtime-{}-to-{}.png",
        days::format_date(from),
        days::format_date(to)
    ))
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;
    use crate::assets::decode::MAX_DIMENSION;

    fn encoded(image: &RgbaImage, format: ImageFormat) -> Vec<u8> {
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), format)
            .expect("encode");
        bytes
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        encoded(
            &RgbaImage::from_pixel(width, height, Rgba([200, 100, 50, 255])),
            ImageFormat::Png,
        )
    }

    #[track_caller]
    fn refused(bytes: &[u8]) -> CoreError {
        clean_chart_image(bytes).expect_err("refused")
    }

    #[track_caller]
    fn assert_field(error: &CoreError, wanted: &str) {
        assert_eq!(error.code(), "validation.invalid", "{error:?}");
        assert!(
            matches!(error, CoreError::Validation { field: Some(field), .. } if field == wanted),
            "{error:?}"
        );
    }

    #[test]
    fn a_png_keeps_its_pixels_and_nothing_else() {
        let mut image = RgbaImage::from_pixel(40, 20, Rgba([1, 2, 3, 255]));
        image.put_pixel(7, 3, Rgba([250, 0, 9, 128]));
        let mut bytes = encoded(&image, ImageFormat::Png);
        // Data behind the end of the image, as a file that is two formats at once has.
        bytes.extend_from_slice(b"<script>alert(1)</script>");

        let clean = clean_chart_image(&bytes).expect("a plain picture");
        assert!(!clean.windows(8).any(|part| part == b"<script>"));
        let back = image::load_from_memory_with_format(&clean, ImageFormat::Png).expect("a PNG");
        assert_eq!(back.into_rgba8(), image);
    }

    #[test]
    fn too_many_bytes_are_refused_before_anything_reads_them() {
        let mut bytes = png(4, 4);
        bytes.resize(MAX_CHART_IMAGE_BYTES, 0);
        assert!(
            clean_chart_image(&bytes).is_ok(),
            "the limit itself is fine"
        );
        bytes.push(0);
        assert_field(&refused(&bytes), "image");
    }

    #[test]
    fn other_formats_and_no_format_are_refused() {
        let image = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        let webp = encoded(&image, ImageFormat::WebP);
        let ico = encoded(&image, ImageFormat::Ico);
        for bytes in [
            &b""[..],
            b"\x89PNG",
            b"GIF89a",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
            b"MZ\x90\0",
            &webp,
            &ico,
        ] {
            assert_field(&refused(bytes), "image");
        }
    }

    #[test]
    fn a_damaged_or_cut_png_is_refused() {
        let whole = png(64, 64);
        for bytes in [&whole[..8], &whole[..20], &whole[..whole.len() / 2]] {
            assert_eq!(refused(bytes).code(), "assets.invalid_image");
        }
    }

    #[test]
    fn a_side_over_the_limit_is_refused() {
        assert!(clean_chart_image(&png(MAX_DIMENSION, 1)).is_ok());
        for bytes in [png(MAX_DIMENSION + 1, 1), png(1, MAX_DIMENSION + 1)] {
            assert_eq!(refused(&bytes).code(), "assets.invalid_image");
        }
    }

    #[test]
    fn the_file_name_is_made_from_the_dates() {
        assert_eq!(
            chart_file_name("2026-01-01", "2026-12-31").expect("name"),
            "gtt-playtime-2026-01-01-to-2026-12-31.png"
        );
        assert_eq!(
            chart_file_name("2026-02-03", "2026-02-03").expect("name"),
            "gtt-playtime-2026-02-03-to-2026-02-03.png"
        );
    }

    #[test]
    fn a_text_that_is_no_date_never_reaches_the_file_name() {
        for bad in [
            "",
            "../../x",
            "2026-02-30",
            "2026-01-01/..",
            "C:\\x",
            "2026-1-1",
        ] {
            assert_field(
                &chart_file_name(bad, "2026-12-31").expect_err("from"),
                "from",
            );
            assert_field(&chart_file_name("2026-01-01", bad).expect_err("to"), "to");
        }
        assert_field(
            &chart_file_name("2026-01-02", "2026-01-01").expect_err("order"),
            "from",
        );
    }
}
