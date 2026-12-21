//! The SVG side of the picture pipeline ([ADR 0089] § 1): the server's checks
//! (`gtt-server` `cloud-server/src/pictures/svg.rs`), repeated on the desktop before `usvg` sees
//! the file, and the rendering with nothing from outside.
//!
//! - At most [`PICTURE_SVG_MAX_BYTES`], UTF-8 (no SVGZ: `usvg` is built without it).
//! - Parsed once by `roxmltree` with DTDs refused: a `DOCTYPE` is an error, so no entity is
//!   declared or expanded. The parse stops at [`MAX_XML_NODES`] nodes of any kind.
//! - At most [`MAX_DEPTH`] levels of nesting (the root element is level 1) and [`MAX_ELEMENTS`]
//!   elements, counted on that tree as written. `usvg` also gets [`MAX_DEPTH`] as its own limit.
//! - [`MAX_ELEMENTS`] also bounds the elements counted with every `use` replaced by what it refers
//!   to ([`expanded_elements`]), so a `use` bomb is refused before `usvg` makes the copies. A
//!   `use` that refers to itself or to an element around it is refused too.
//! - After `usvg` built its tree, its nodes are counted with the copies, clip paths, masks,
//!   patterns and filter primitives ([`tree_nodes`]): more than [`MAX_ELEMENTS`] is refused before
//!   anything is drawn.
//! - `usvg` converts with no resource folder and an image resolver that resolves nothing: an
//!   `<image>` or `<feImage>` that names a file, a URL or a `data:` URL is left out. No file is
//!   read, nothing is fetched, no embedded image is decoded.
//! - `usvg` is built without text support, so it has no font database: text is not drawn.
//! - The intrinsic size must be 1 to 8192 a side (after rounding to whole pixels).
//!
//! The server runs the drawing in a worker process with a time limit. The desktop draws on the
//! blocking pool: the file is the user's own pick, so a slow file only costs the user's own wait.
//!
//! [ADR 0089]: ../../../../../docs/decisions/0089-d2-owner-decisions-the-picture-crop-step-last-write-wins-the-private-session-toggle-and-no-presence-for-private-runs.md

use std::collections::HashMap;

use image::RgbaImage;
use protocol::{PICTURE_MAX_SIDE, PICTURE_SVG_MAX_BYTES};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{self, Group, ImageHrefResolver, Node, roxmltree};

use super::pipeline::Square;
use crate::error::{CoreResult, PictureFailure};

/// The most levels of nesting of an SVG; the root element is level 1.
pub(crate) const MAX_DEPTH: u32 = 64;

/// The most elements of an SVG: as written, with the copies of `use`, and in `usvg`'s tree.
pub(crate) const MAX_ELEMENTS: usize = 10_000;

/// The deepest nesting of `usvg`'s tree that [`tree_nodes`] walks: far above what [`MAX_DEPTH`]
/// lets `usvg` build.
const MAX_TREE_DEPTH: u32 = 1024;

/// The most XML nodes of any kind that the parser reads before it gives up.
const MAX_XML_NODES: u32 = 100_000;

fn invalid() -> crate::error::CoreError {
    PictureFailure::Invalid.into()
}

/// The usvg options: nothing from outside. See the module docs.
fn options() -> usvg::Options<'static> {
    usvg::Options {
        resources_dir: None,
        image_href_resolver: ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        max_depth: MAX_DEPTH,
        ..usvg::Options::default()
    }
}

/// Parses an SVG and checks it against the limits of the module docs.
fn parse(bytes: &[u8]) -> CoreResult<roxmltree::Document<'_>> {
    if bytes.len() as u64 > PICTURE_SVG_MAX_BYTES {
        return Err(PictureFailure::TooLarge.into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let document = roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: MAX_XML_NODES,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|error| {
        tracing::debug!(%error, "an SVG picture does not parse");
        invalid()
    })?;
    check_limits(&document)?;
    if expanded_elements(&document)? > MAX_ELEMENTS {
        return Err(invalid());
    }
    Ok(document)
}

/// The element that a `use` refers to, as `usvg` finds it: `href` without a namespace first, then
/// `xlink:href`, and only a `#id` in this document.
fn use_target<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    ids: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
) -> Option<roxmltree::Node<'a, 'input>> {
    const XLINK: &str = "http://www.w3.org/1999/xlink";
    let value = node
        .attributes()
        .find(|a| a.name() == "href" && a.namespace().is_none())
        .or_else(|| {
            node.attributes()
                .find(|a| a.name() == "href" && a.namespace() == Some(XLINK))
        })?
        .value();
    let id = value.trim().strip_prefix('#')?;
    ids.get(id).copied()
}

/// The elements of the document with every `use` counted as itself plus the elements of what it
/// refers to. Saturates above [`MAX_ELEMENTS`]. A `use` that refers to itself or to an element
/// around it is refused. Walked without recursion, each element once.
fn expanded_elements(document: &roxmltree::Document<'_>) -> CoreResult<usize> {
    /// The child elements, and what a `use` refers to.
    fn dependencies<'a, 'input>(
        node: roxmltree::Node<'a, 'input>,
        ids: &HashMap<&'a str, roxmltree::Node<'a, 'input>>,
    ) -> Vec<roxmltree::Node<'a, 'input>> {
        let target = (node.tag_name().name() == "use")
            .then(|| use_target(node, ids))
            .flatten();
        node.children()
            .filter(roxmltree::Node::is_element)
            .chain(target)
            .collect()
    }
    let ids: HashMap<&str, roxmltree::Node<'_, '_>> = document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .filter_map(|node| node.attribute("id").map(|id| (id, node)))
        .collect();
    // `None` while the element is being counted: met again then, it is a cycle.
    let mut counts: HashMap<roxmltree::NodeId, Option<usize>> = HashMap::new();
    let mut stack = vec![(document.root_element(), false)];
    while let Some((node, children_done)) = stack.pop() {
        if children_done {
            let total = dependencies(node, &ids)
                .into_iter()
                .map(|dependency| counts.get(&dependency.id()).copied().flatten().unwrap_or(0))
                .fold(1usize, usize::saturating_add)
                .min(MAX_ELEMENTS + 1);
            counts.insert(node.id(), Some(total));
            continue;
        }
        match counts.get(&node.id()) {
            Some(Some(_)) => continue,
            Some(None) => return Err(invalid()),
            None => {}
        }
        counts.insert(node.id(), None);
        stack.push((node, true));
        for dependency in dependencies(node, &ids) {
            match counts.get(&dependency.id()) {
                Some(Some(_)) => {}
                Some(None) => return Err(invalid()),
                None => stack.push((dependency, false)),
            }
        }
    }
    Ok(counts
        .get(&document.root_element().id())
        .copied()
        .flatten()
        .unwrap_or(0))
}

/// The nodes of `usvg`'s tree, with the copies that `use` made, the nodes under clip paths,
/// masks, patterns and `feImage`s, and every filter primitive. Stops counting above
/// [`MAX_ELEMENTS`].
fn tree_nodes(root: &Group) -> CoreResult<usize> {
    fn walk(group: &Group, depth: u32, count: &mut usize) -> CoreResult<()> {
        if depth > MAX_TREE_DEPTH {
            return Err(invalid());
        }
        for node in group.children() {
            *count += 1;
            if let Node::Group(inner) = node {
                *count += inner
                    .filters()
                    .iter()
                    .map(|filter| filter.primitives().len())
                    .sum::<usize>();
                walk(inner, depth + 1, count)?;
            }
            if *count > MAX_ELEMENTS {
                return Ok(());
            }
            let mut result = Ok(());
            node.subroots(|subroot| {
                if result.is_ok() && *count <= MAX_ELEMENTS {
                    result = walk(subroot, depth + 1, count);
                }
            });
            result?;
            if *count > MAX_ELEMENTS {
                return Ok(());
            }
        }
        Ok(())
    }
    let mut count = 0;
    walk(root, 0, &mut count)?;
    Ok(count)
}

/// [`MAX_DEPTH`] and [`MAX_ELEMENTS`], walked without recursion, never deeper than the limit.
fn check_limits(document: &roxmltree::Document<'_>) -> CoreResult<()> {
    let mut elements = 0usize;
    let mut stack = vec![(document.root_element(), 1u32)];
    while let Some((node, depth)) = stack.pop() {
        elements += 1;
        if elements > MAX_ELEMENTS || depth > MAX_DEPTH {
            return Err(invalid());
        }
        stack.extend(
            node.children()
                .filter(roxmltree::Node::is_element)
                .map(|child| (child, depth + 1)),
        );
    }
    Ok(())
}

/// One side of the intrinsic size in whole pixels: 1 to [`PICTURE_MAX_SIDE`].
fn side(value: f32) -> CoreResult<u32> {
    let rounded = value.round();
    #[allow(clippy::cast_precision_loss)] // 8192 is exact in an f32.
    let max = PICTURE_MAX_SIDE as f32;
    if rounded.is_finite() && rounded >= 1.0 && rounded <= max {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // 1 to 8192.
        Ok(rounded as u32)
    } else {
        Err(invalid())
    }
}

/// A checked SVG, ready to render.
pub(crate) struct Svg {
    tree: usvg::Tree,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

impl Svg {
    /// Checks and converts an SVG (see the module docs).
    ///
    /// # Errors
    ///
    /// `pictures.too_large` over 1 MiB; `pictures.invalid` for anything that breaks a check.
    pub(crate) fn load(bytes: &[u8]) -> CoreResult<Self> {
        let document = parse(bytes)?;
        let tree = usvg::Tree::from_xmltree(&document, &options()).map_err(|error| {
            tracing::debug!(%error, "usvg refused an SVG picture");
            invalid()
        })?;
        drop(document);
        if tree_nodes(tree.root())? > MAX_ELEMENTS {
            return Err(invalid());
        }
        let size = tree.size();
        let (width, height) = (side(size.width())?, side(size.height())?);
        Ok(Self {
            tree,
            width,
            height,
        })
    }

    /// The whole image scaled by `scale` into a pixmap of `width` by `height` (both at least 1),
    /// straight alpha.
    pub(crate) fn render_whole(
        &self,
        width: u32,
        height: u32,
        scale: f32,
    ) -> CoreResult<RgbaImage> {
        self.render(width, height, Transform::from_scale(scale, scale))
    }

    /// Only the crop square, straight into a `side` by `side` pixmap, straight alpha.
    pub(crate) fn render_square(&self, square: Square, side: u32) -> CoreResult<RgbaImage> {
        #[allow(clippy::cast_precision_loss)] // Sides of at most 8192 are exact.
        let scale = side as f32 / square.size as f32;
        #[allow(clippy::cast_precision_loss)]
        let transform = Transform::from_row(
            scale,
            0.0,
            0.0,
            scale,
            -(square.x as f32) * scale,
            -(square.y as f32) * scale,
        );
        self.render(side, side, transform)
    }

    fn render(&self, width: u32, height: u32, transform: Transform) -> CoreResult<RgbaImage> {
        let mut pixmap = Pixmap::new(width, height).ok_or_else(invalid)?;
        resvg::render(&self.tree, transform, &mut pixmap.as_mut());
        // tiny-skia's pixels are premultiplied.
        let mut image = RgbaImage::from_raw(width, height, pixmap.take()).ok_or_else(invalid)?;
        super::pipeline::demultiply(&mut image);
        Ok(image)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn svg(body: &str) -> String {
        format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100">{body}</svg>"#)
    }

    fn nested(levels: usize) -> String {
        let mut text =
            String::from(r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">"#);
        text.push_str(&"<g>".repeat(levels - 1));
        text.push_str(&"</g>".repeat(levels - 1));
        text.push_str("</svg>");
        text
    }

    fn code(result: CoreResult<impl Sized>) -> String {
        result.err().map(|e| e.code()).unwrap_or_default()
    }

    #[test]
    fn the_depth_and_element_limits_are_exact() {
        assert!(parse(nested(64).as_bytes()).is_ok());
        assert_eq!(code(parse(nested(65).as_bytes())), "pictures.invalid");
        let many = |count: usize| svg(&"<rect/>".repeat(count - 1));
        assert!(parse(many(MAX_ELEMENTS).as_bytes()).is_ok());
        assert_eq!(
            code(parse(many(MAX_ELEMENTS + 1).as_bytes())),
            "pictures.invalid"
        );
    }

    #[test]
    fn a_very_deep_document_is_refused_without_a_stack_overflow() {
        let text = nested(140_000);
        assert!(text.len() as u64 <= PICTURE_SVG_MAX_BYTES);
        assert_eq!(code(parse(text.as_bytes())), "pictures.invalid");
    }

    fn use_bomb(fan: usize, levels: usize) -> String {
        let mut text = String::from(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="100" height="100"><defs><path id="l0" d="M0 0 L100 100 L0 100 Z" stroke="red" stroke-width="3" stroke-dasharray="1 1"/>"#,
        );
        for level in 1..=levels {
            text.push_str(&format!(r#"<g id="l{level}">"#));
            for _ in 0..fan {
                text.push_str(&format!(r##"<use href="#l{}"/>"##, level - 1));
            }
            text.push_str("</g>");
        }
        text.push_str(&format!(r##"</defs><use href="#l{levels}"/></svg>"##));
        text
    }

    #[test]
    fn a_use_bomb_is_refused_before_usvg_copies_it() {
        let bomb = use_bomb(20, 4);
        assert!(bomb.len() < 2000);
        let started = std::time::Instant::now();
        assert_eq!(code(Svg::load(bomb.as_bytes())), "pictures.invalid");
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(Svg::load(use_bomb(10, 2).as_bytes()).is_ok());
        let xlink = use_bomb(20, 4)
            .replace(
                "<svg ",
                r#"<svg xmlns:xlink="http://www.w3.org/1999/xlink" "#,
            )
            .replace("<use href=", "<use xlink:href=");
        assert_eq!(code(Svg::load(xlink.as_bytes())), "pictures.invalid");
    }

    #[test]
    fn a_use_cycle_is_refused() {
        for body in [
            r##"<g id="a"><use href="#a"/></g>"##,
            r##"<use id="u" href="#u"/>"##,
            r##"<g id="a"><use href="#b"/></g><g id="b"><use href="#a"/></g>"##,
        ] {
            assert_eq!(code(Svg::load(svg(body).as_bytes())), "pictures.invalid");
        }
        assert!(
            Svg::load(svg(r##"<rect id="r" width="5" height="5"/><use href="#r"/>"##).as_bytes())
                .is_ok()
        );
    }

    #[test]
    fn the_nodes_of_usvgs_tree_are_counted() {
        let with_vertices = |count: usize| {
            let points: Vec<String> = (0..count)
                .map(|i| format!("{} {}", i % 100, i / 100))
                .collect();
            svg(&format!(
                r#"<marker id="m" markerWidth="2" markerHeight="2">{}</marker><polyline fill="none" stroke="black" points="{}" marker-mid="url(#m)"/>"#,
                r#"<rect width="1" height="1"/>"#.repeat(8),
                points.join(" "),
            ))
        };
        assert!(Svg::load(with_vertices(100).as_bytes()).is_ok());
        let many = with_vertices(2000);
        assert!(parse(many.as_bytes()).is_ok(), "fine as written");
        assert_eq!(code(Svg::load(many.as_bytes())), "pictures.invalid");
    }

    #[test]
    fn a_doctype_is_refused_even_without_entities() {
        assert!(Svg::load(svg("").as_bytes()).is_ok());
        let doctype = format!("<!DOCTYPE svg>{}", svg(""));
        assert_eq!(code(Svg::load(doctype.as_bytes())), "pictures.invalid");
    }

    /// An `<image>` that names a file, a URL or a `data:` URL draws nothing: the resolver resolves
    /// nothing, so the picture is the same as without it.
    #[test]
    fn external_and_data_images_are_left_out() {
        let red_png = {
            use base64::Engine;
            let image = RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
            let png = crate::assets::decode::encode_png(&image).unwrap();
            base64::engine::general_purpose::STANDARD.encode(png)
        };
        let blank = Svg::load(svg("").as_bytes()).unwrap();
        let blank = blank.render_whole(100, 100, 1.0).unwrap();
        for href in [
            "file:///etc/passwd".to_owned(),
            "/etc/hosts".to_owned(),
            "http://example.invalid/a.png".to_owned(),
            format!("data:image/png;base64,{red_png}"),
        ] {
            let text = svg(&format!(
                r#"<image href="{href}" width="100" height="100"/>"#
            ));
            let loaded = Svg::load(text.as_bytes()).unwrap();
            assert_eq!(loaded.render_whole(100, 100, 1.0).unwrap(), blank, "{href}");
        }
    }

    #[test]
    fn the_intrinsic_size_must_be_1_to_8192_pixels() {
        assert_eq!(side(1.0).unwrap(), 1);
        assert_eq!(side(8192.4).unwrap(), 8192);
        assert!(side(0.4).is_err());
        assert!(side(8192.6).is_err());
        assert!(side(f32::NAN).is_err());
    }
}
