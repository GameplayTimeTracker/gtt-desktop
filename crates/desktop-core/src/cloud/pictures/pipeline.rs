//! The image pipeline of the profile picture ([ADR 0090] § Pictures). Every function blocks: call
//! them from `spawn_blocking`.
//!
//! - **The format comes from the bytes** ([`PictureFormat::sniff`]): PNG, JPEG or WebP by its magic
//!   number, SVG by an XML root element `svg` after an optional BOM, XML declaration, comments,
//!   a `DOCTYPE` (which the SVG checks then refuse) and white space. Anything else is
//!   `pictures.unsupported_type`. A file over 10 MiB, an SVG over 1 MiB, is `pictures.too_large`.
//! - **A raster** ([`decode_raster`]): its sides are read from the header before any pixel is
//!   decoded, and 0 or over 8192 is `pictures.invalid`. It is decoded with the asset pipeline's
//!   limits (8192 a side, 256 MiB, the output buffer counted) and turned by its EXIF orientation.
//! - **An SVG** passes the server's checks ([`super::svg`]) and is drawn by `resvg`.
//! - **The preview** ([`prepare`]) is a PNG of at most [`PREVIEW_SIDE`] pixels on the longer side
//!   (an SVG is drawn at that size, also when it is smaller), as a `data:image/png;base64,` URL,
//!   with the image's own width and height: after the orientation, an SVG's intrinsic size. The
//!   crop square is in those pixels, not in the preview's.
//! - **The picture** ([`render_crop`]) is the crop square, clamped as the web UI clamps it
//!   ([`clamp_square`]), scaled to [`PICTURE_SIDE`] with Lanczos3 on premultiplied alpha (an SVG:
//!   only the square, drawn straight at that size), encoded as a new PNG. Nothing of the file
//!   survives but its pixels.
//! - **A download from the server** ([`decode_download`]) is untrusted: `Content-Type:
//!   image/webp`, at most [`MAX_DOWNLOAD_BYTES`], the WebP magic number, sides of at most
//!   [`MAX_DOWNLOAD_SIDE`] read before decoding, decoded with limits; anything else is
//!   `cloud.bad_response`.
//!
//! [ADR 0090]: ../../../../../docs/decisions/0090-d2-presence-privacy-pictures-and-sgdb-images-on-the-desktop.md

use std::io::Cursor;

use base64::Engine;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader, Limits, Rgba, RgbaImage};
use protocol::{PICTURE_MAX_BYTES, PICTURE_MAX_SIDE, PICTURE_SVG_MAX_BYTES, PictureCrop};
use serde::{Deserialize, Serialize};

use super::svg::Svg;
use crate::assets::decode::{MAX_DIMENSION, encode_png, limits};
use crate::error::{CloudFailure, CoreError, CoreResult, PictureFailure};

/// The longest side of the crop step's preview.
pub const PREVIEW_SIDE: u32 = 1024;

/// The side of the local picture.
pub const PICTURE_SIDE: u32 = 512;

/// The side of a history preview.
pub const HISTORY_PREVIEW_SIDE: u32 = 128;

/// The largest picture download from the server.
pub const MAX_DOWNLOAD_BYTES: usize = 2 * 1024 * 1024;

/// The longest side of a picture download.
pub const MAX_DOWNLOAD_SIDE: u32 = 1024;

/// The prefix of a preview's data URL.
const DATA_URL_PREFIX: &str = "data:image/png;base64,";

/// The format of a picked picture, from its bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum PictureFormat {
    Png,
    Jpeg,
    Webp,
    Svg,
}

impl PictureFormat {
    /// The `Content-Type` of the upload.
    #[must_use]
    pub const fn content_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
            Self::Svg => "image/svg+xml",
        }
    }

    /// The format of a stored `content_type` (an outbox payload), if it is one.
    #[must_use]
    pub fn from_content_type(content_type: &str) -> Option<Self> {
        [Self::Png, Self::Jpeg, Self::Webp, Self::Svg]
            .into_iter()
            .find(|format| format.content_type() == content_type)
    }

    /// The format the bytes show (see the module docs), or `None`.
    #[must_use]
    pub fn sniff(bytes: &[u8]) -> Option<Self> {
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            Some(Self::Png)
        } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            Some(Self::Jpeg)
        } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(Self::Webp)
        } else if looks_like_svg(bytes) {
            Some(Self::Svg)
        } else {
            None
        }
    }

    const fn image_format(self) -> Option<image::ImageFormat> {
        match self {
            Self::Png => Some(image::ImageFormat::Png),
            Self::Jpeg => Some(image::ImageFormat::Jpeg),
            Self::Webp => Some(image::ImageFormat::WebP),
            Self::Svg => None,
        }
    }
}

/// Whether the first element of the text is `<svg`: after an optional UTF-8 BOM, white space, an
/// XML declaration, comments, processing instructions and a `DOCTYPE`.
fn looks_like_svg(bytes: &[u8]) -> bool {
    let mut rest = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    loop {
        rest = trim_start(rest);
        if rest.starts_with(b"<?") {
            let Some(end) = find(rest, b"?>") else {
                return false;
            };
            rest = &rest[end + 2..];
        } else if rest.starts_with(b"<!--") {
            let Some(end) = find(&rest[4..], b"-->") else {
                return false;
            };
            rest = &rest[4 + end + 3..];
        } else if rest.starts_with(b"<!DOCTYPE") {
            // An internal subset ends with `]>`; a plain one with `>`.
            let close = rest.iter().position(|&b| b == b'>');
            let open = rest.iter().position(|&b| b == b'[');
            let end = match (open, close) {
                (Some(open), Some(close)) if open < close => find(rest, b"]>").map(|e| e + 1),
                (_, close) => close,
            };
            let Some(end) = end else {
                return false;
            };
            rest = &rest[end + 1..];
        } else {
            break;
        }
    }
    rest.strip_prefix(b"<svg").is_some_and(|after| {
        matches!(
            after.first(),
            Some(b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        )
    })
}

fn trim_start(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    &bytes[start..]
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// A square in pixels of the image as it is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Square {
    pub x: u32,
    pub y: u32,
    pub size: u32,
}

impl From<Square> for PictureCrop {
    fn from(square: Square) -> Self {
        Self {
            x: square.x,
            y: square.y,
            size: square.size,
        }
    }
}

/// The smallest square: 32 pixels, or the whole short side of a smaller image (the web UI's
/// `minSize`).
#[must_use]
pub fn min_size(width: u32, height: u32) -> u32 {
    32.min(width.min(height))
}

/// The crop square moved and resized the least that is needed to lie inside an image of `width`
/// by `height` (both at least 1): the web UI's `clampSquare`.
#[must_use]
pub fn clamp_square(crop: PictureCrop, width: u32, height: u32) -> Square {
    let size = crop
        .size
        .max(min_size(width, height))
        .min(width.min(height))
        .max(1);
    Square {
        x: crop.x.min(width - size),
        y: crop.y.min(height - size),
        size,
    }
}

/// A side of an input: 1 to 8192.
fn check_side(side: u32) -> CoreResult<()> {
    if (1..=PICTURE_MAX_SIDE).contains(&side) {
        Ok(())
    } else {
        Err(PictureFailure::Invalid.into())
    }
}

/// The size checks of a picked file whose format is known.
///
/// # Errors
///
/// `pictures.too_large`.
pub fn check_size(format: PictureFormat, len: usize) -> CoreResult<()> {
    let max = match format {
        PictureFormat::Svg => PICTURE_SVG_MAX_BYTES,
        _ => PICTURE_MAX_BYTES,
    };
    if len as u64 > max {
        return Err(PictureFailure::TooLarge.into());
    }
    Ok(())
}

/// The format of a picked file, with [`check_size`].
///
/// # Errors
///
/// `pictures.too_large`, `pictures.unsupported_type`.
pub fn identify(bytes: &[u8]) -> CoreResult<PictureFormat> {
    if bytes.len() as u64 > PICTURE_MAX_BYTES {
        return Err(PictureFailure::TooLarge.into());
    }
    let format = PictureFormat::sniff(bytes).ok_or(PictureFailure::UnsupportedType)?;
    check_size(format, bytes.len())?;
    Ok(format)
}

fn invalid(error: &image::ImageError) -> CoreError {
    tracing::debug!(%error, "a picture could not be decoded");
    PictureFailure::Invalid.into()
}

/// Decodes a raster with `limits`, its sides checked by `check` before any pixel is decoded, and
/// turned by its EXIF orientation.
fn decode_with(
    bytes: &[u8],
    format: image::ImageFormat,
    limits: &Limits,
    check: impl Fn(u32, u32) -> CoreResult<()>,
    fail: impl Fn(&image::ImageError) -> CoreError,
) -> CoreResult<DynamicImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits.clone());
    let mut decoder = reader.into_decoder().map_err(|e| fail(&e))?;
    let (width, height) = decoder.dimensions();
    check(width, height)?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    // The output buffer counts against the allocation limit, as `ImageReader::decode` does it.
    let mut rest = limits.clone();
    rest.reserve(decoder.total_bytes()).map_err(|e| fail(&e))?;
    decoder.set_limits(rest).map_err(|e| fail(&e))?;
    // The first frame of an animated PNG or WebP.
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| fail(&e))?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Decodes a picked raster: see the module docs.
///
/// # Errors
///
/// `pictures.invalid`.
pub fn decode_raster(bytes: &[u8], format: PictureFormat) -> CoreResult<DynamicImage> {
    let image_format = format.image_format().ok_or(PictureFailure::Invalid)?;
    decode_with(
        bytes,
        image_format,
        &limits(MAX_DIMENSION),
        |width, height| {
            check_side(width)?;
            check_side(height)
        },
        invalid,
    )
}

/// What the crop step shows: the format, the image's own size and the preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    pub format: PictureFormat,
    pub width: u32,
    pub height: u32,
    /// A `data:image/png;base64,` URL.
    pub preview: String,
}

/// The size of the preview of an image of `width` by `height`: the longer side `side`, the other
/// one in proportion, at least 1.
fn preview_size(width: u32, height: u32, side: u32) -> (u32, u32, f32) {
    let scale = f64::from(side) / f64::from(width.max(height));
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1 to `side`.
    let scaled = |v: u32| ((f64::from(v) * scale).round() as u32).clamp(1, side);
    #[allow(clippy::cast_possible_truncation)]
    (scaled(width), scaled(height), scale as f32)
}

/// Checks a picked file and makes the crop step's preview: see the module docs.
///
/// # Errors
///
/// `pictures.too_large`, `pictures.unsupported_type`, `pictures.invalid`.
pub fn prepare(bytes: &[u8]) -> CoreResult<Prepared> {
    let format = identify(bytes)?;
    let (width, height, preview) = if format == PictureFormat::Svg {
        let svg = Svg::load(bytes)?;
        let (pw, ph, scale) = preview_size(svg.width, svg.height, PREVIEW_SIDE);
        (svg.width, svg.height, svg.render_whole(pw, ph, scale)?)
    } else {
        let image = decode_raster(bytes, format)?;
        let (width, height) = (image.width(), image.height());
        let preview = if width <= PREVIEW_SIDE && height <= PREVIEW_SIDE {
            image.into_rgba8()
        } else {
            let (pw, ph, _) = preview_size(width, height, PREVIEW_SIDE);
            image
                .resize_exact(pw, ph, FilterType::Lanczos3)
                .into_rgba8()
        };
        (width, height, preview)
    };
    Ok(Prepared {
        format,
        width,
        height,
        preview: data_url(&encode_png(&preview)?),
    })
}

/// The local picture: the crop square of a picked file, [`PICTURE_SIDE`] a side, as PNG. The
/// crop is clamped into the image first ([`clamp_square`]).
///
/// # Errors
///
/// As [`prepare`].
pub fn render_crop(bytes: &[u8], crop: PictureCrop) -> CoreResult<Vec<u8>> {
    let format = identify(bytes)?;
    let square = if format == PictureFormat::Svg {
        let svg = Svg::load(bytes)?;
        let square = clamp_square(crop, svg.width, svg.height);
        svg.render_square(square, PICTURE_SIDE)?
    } else {
        let image = decode_raster(bytes, format)?;
        let square = clamp_square(crop, image.width(), image.height());
        let part = image
            .crop_imm(square.x, square.y, square.size, square.size)
            .into_rgba8();
        drop(image);
        scale_square(part, PICTURE_SIDE)
    };
    encode_png(&square)
}

/// A square image scaled to `side` with Lanczos3 on premultiplied alpha, so that a transparent
/// edge gets no dark fringe. The same image when it has that size.
#[must_use]
pub fn scale_square(mut image: RgbaImage, side: u32) -> RgbaImage {
    if image.dimensions() == (side, side) {
        return image;
    }
    premultiply(&mut image);
    let mut scaled = image::imageops::resize(&image, side, side, FilterType::Lanczos3);
    demultiply(&mut scaled);
    scaled
}

/// Straight alpha to premultiplied, in place.
fn premultiply(image: &mut RgbaImage) {
    for Rgba(pixel) in image.pixels_mut() {
        let alpha = u16::from(pixel[3]);
        for channel in &mut pixel[..3] {
            #[allow(clippy::cast_possible_truncation)] // At most 255.
            {
                *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
            }
        }
    }
}

/// Premultiplied alpha to straight, in place. A colour channel above the alpha (Lanczos3 rings a
/// little) is cut to it first.
pub(crate) fn demultiply(image: &mut RgbaImage) {
    for Rgba(pixel) in image.pixels_mut() {
        let alpha = pixel[3];
        if alpha == 0 {
            pixel[..3].fill(0);
            continue;
        }
        let alpha16 = u16::from(alpha);
        for channel in &mut pixel[..3] {
            let value = u16::from((*channel).min(alpha));
            #[allow(clippy::cast_possible_truncation)] // At most 255.
            {
                *channel = ((value * 255 + alpha16 / 2) / alpha16) as u8;
            }
        }
    }
}

/// A PNG as a `data:image/png;base64,` URL.
#[must_use]
pub fn data_url(png: &[u8]) -> String {
    let mut url = String::from(DATA_URL_PREFIX);
    base64::engine::general_purpose::STANDARD.encode_string(png, &mut url);
    url
}

fn bad_response() -> CoreError {
    CloudFailure::BadResponse.into()
}

/// Checks and decodes a picture download from the server (see the module docs), scaled to at most
/// [`PICTURE_SIDE`].
///
/// # Errors
///
/// `cloud.bad_response`.
pub fn decode_download(content_type: Option<&str>, bytes: &[u8]) -> CoreResult<RgbaImage> {
    let essence = content_type
        .and_then(|value| value.split(';').next())
        .map(|value| value.trim().to_ascii_lowercase());
    if essence.as_deref() != Some("image/webp")
        || bytes.len() > MAX_DOWNLOAD_BYTES
        || PictureFormat::sniff(bytes) != Some(PictureFormat::Webp)
    {
        tracing::warn!("the server sent a picture that is not a small WebP");
        return Err(bad_response());
    }
    let mut download_limits = limits(MAX_DIMENSION);
    download_limits.max_image_width = Some(MAX_DOWNLOAD_SIDE);
    download_limits.max_image_height = Some(MAX_DOWNLOAD_SIDE);
    let image = decode_with(
        bytes,
        image::ImageFormat::WebP,
        &download_limits,
        |width, height| {
            if (1..=MAX_DOWNLOAD_SIDE).contains(&width) && (1..=MAX_DOWNLOAD_SIDE).contains(&height)
            {
                Ok(())
            } else {
                tracing::warn!(width, height, "the server sent a picture that is too large");
                Err(bad_response())
            }
        },
        |error| {
            tracing::warn!(%error, "the server sent a picture that does not decode");
            bad_response()
        },
    )?;
    Ok(crate::assets::decode::fit(image.into_rgba8(), PICTURE_SIDE))
}
