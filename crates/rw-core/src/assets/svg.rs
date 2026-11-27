//! Offline SVG previews. The scanner holds the source and cache directory pins.
use crate::dirs::{check_file_if_present, disk};
use anyhow::{Context, Result, ensure};
use resvg::{tiny_skia, usvg};
use std::{io::Read, path::Path};
use usvg::roxmltree;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const POSTER_EDGE: f32 = 640.0;

fn document(source: &str) -> Result<roxmltree::Document<'_>> {
    ensure!(
        !source.contains("<!DOCTYPE"),
        "SVG previews do not support DTDs"
    );
    let doc = roxmltree::Document::parse_with_options(
        source,
        roxmltree::ParsingOptions {
            nodes_limit: 20_000,
            ..Default::default()
        },
    )
    .context("invalid SVG XML")?;
    ensure!(
        doc.root_element()
            .has_tag_name(("http://www.w3.org/2000/svg", "svg")),
        "expected an SVG document"
    );
    for node in doc.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        // A pattern allocates its own tile at its requested size, independently
        // of the bounded destination surface. Embedded image data is unnecessary
        // for vector logos and is not passed to any other decoder.
        ensure!(
            !matches!(
                name,
                "script" | "foreignObject" | "image" | "feImage" | "pattern"
            ),
            "SVG preview does not support <{name}>"
        );
        for attr in node.attributes() {
            ensure!(
                !attr.name().starts_with("on"),
                "SVG preview does not support event handlers"
            );
            if attr.name() == "href" {
                ensure!(
                    attr.value().trim().starts_with('#'),
                    "SVG preview requires local fragment references"
                );
            }
        }
        if let Some(bounds) = node.attribute("viewBox") {
            let nums: Vec<f32> = bounds
                .split(|c: char| c == ',' || c.is_ascii_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::parse)
                .collect::<std::result::Result<_, _>>()
                .context("SVG viewBox must contain four finite numbers")?;
            ensure!(
                nums.len() == 4
                    && nums.iter().all(|n| n.is_finite())
                    && nums[2] > 0.0
                    && nums[3] > 0.0,
                "SVG viewBox must have finite coordinates and positive dimensions"
            );
        }
    }
    Ok(doc)
}

fn local_paint(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    if lower.contains("@import") {
        return false;
    }
    let mut rest = lower.as_str();
    while let Some((_, tail)) = rest.split_once("url(") {
        let Some((target, next)) = tail.split_once(')') else {
            return false;
        };
        if !target.trim().trim_matches(['\'', '"']).starts_with('#') {
            return false;
        }
        rest = next;
    }
    true
}

fn artwork(source: &str, brand: bool, poster: bool) -> Result<usvg::Tree> {
    ensure!(
        source.len() as u64 <= MAX_BYTES,
        "SVG exceeds the 2 MiB preview limit"
    );
    let doc = document(source)?;
    if brand {
        ensure!(
            doc.root_element().attribute("viewBox").is_some(),
            "Brand logo needs an explicit SVG viewBox."
        );
    }
    if brand || !poster {
        for node in doc.descendants() {
            ensure!(
                node.pi().is_none_or(|pi| pi.target != "xml-stylesheet"),
                "Brand SVG requires local styling."
            );
            if node.is_element() {
                ensure!(
                    node.attributes()
                        .all(|attr| attr.name() != "base" && local_paint(attr.value())),
                    "Brand SVG must use local paint and font resources."
                );
                if node.has_tag_name(("http://www.w3.org/2000/svg", "style")) {
                    ensure!(
                        node.children()
                            .filter_map(|item| item.text())
                            .all(local_paint),
                        "Brand SVG requires local styles."
                    );
                }
            }
        }
    }
    let mut options = usvg::Options {
        max_depth: 32,
        font_family: "Inter".into(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_string: Box::new(|_, _| None),
            resolve_data: Box::new(|_, _, _| None),
        },
        ..Default::default()
    };
    let fonts = options.fontdb_mut();
    fonts.load_font_data(
        include_bytes!("../../../rw-motion/assets/fonts/Inter-Regular.ttf").to_vec(),
    );
    fonts.load_font_data(
        include_bytes!("../../../rw-motion/assets/fonts/Inter-SemiBold.ttf").to_vec(),
    );
    fonts.load_font_data(
        include_bytes!("../../../rw-motion/assets/fonts/SourceSerif4-Regular.otf").to_vec(),
    );
    fonts.set_sans_serif_family("Inter");
    fonts.set_serif_family("Source Serif 4");
    let tree = usvg::Tree::from_xmltree(&doc, &options).context("cannot interpret SVG artwork")?;
    let size = tree.size();
    ensure!(
        size.width().max(size.height()) <= u32::MAX as f32,
        "SVG dimensions are too large"
    );
    Ok(tree)
}

pub(crate) fn brand_size(source: &str) -> Result<(f64, f64)> {
    let size = artwork(source, true, false)?.size();
    Ok((f64::from(size.width()), f64::from(size.height())))
}

fn raster(
    source: &str,
    brand: bool,
    edge: f32,
    poster: bool,
) -> Result<(u32, u32, tiny_skia::Pixmap)> {
    let tree = artwork(source, brand, poster)?;
    let (w, h) = (tree.size().width(), tree.size().height());
    let scale = edge / w.max(h);
    let scale = if poster { scale.min(1.0) } else { scale };
    let width = (w * scale).round().max(1.0) as u32;
    let height = (h * scale).round().max(1.0) as u32;
    let mut pixels =
        tiny_skia::Pixmap::new(width, height).context("cannot allocate SVG artwork")?;
    if poster && !brand {
        pixels.fill(tiny_skia::Color::WHITE);
    }
    resvg::render(
        &tree,
        tiny_skia::Transform::from_scale(scale, scale),
        &mut pixels.as_mut(),
    );

    Ok((w.round().max(1.0) as u32, h.round().max(1.0) as u32, pixels))
}

pub(crate) fn check_brand(source: &str) -> Result<()> {
    raster(source, true, POSTER_EDGE, true).map(|_| ())
}

/// Premultiplied RGBA for a logo. Keep vector detail at the requested output size.
pub fn render_svg_rgba(path: &Path, edge: u32, brand: bool) -> Result<(u32, u32, Vec<u8>)> {
    ensure!((1..=4096).contains(&edge), "Invalid SVG render dimensions.");
    let mut source = String::new();
    disk::project_snapshot(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut source)?;
    let (_, _, pixels) = raster(&source, brand, edge as f32, false)?;
    Ok((pixels.width(), pixels.height(), pixels.take()))
}

pub(super) fn preview(path: &Path, cache_dir: &Path) -> Result<(u32, u32)> {
    let mut source = String::new();
    disk::project_snapshot(path)?
        .take(MAX_BYTES + 1)
        .read_to_string(&mut source)?;
    let (w, h, poster) = raster(&source, false, POSTER_EDGE, true)?;
    let dest = cache_dir.join("poster.jpg");
    let mut tmp = tempfile::NamedTempFile::new_in(cache_dir)?;
    jpeg_encoder::Encoder::new(tmp.as_file_mut(), 88).encode(
        poster.data(),
        poster.width() as u16,
        poster.height() as u16,
        jpeg_encoder::ColorType::Rgba,
    )?;
    tmp.as_file().sync_all()?;
    check_file_if_present(&dest)?;
    tmp.persist(dest).context("publish SVG poster")?;
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vector_poster_is_jpeg_and_reports_intrinsic_dimensions() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let source = scratch.path().join("mark.svg");
        std::fs::write(
            &source,
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 3200 1600"><rect width="3200" height="1600" fill="navy"/></svg>"#,
        )?;
        assert_eq!(preview(&source, scratch.path())?, (3200, 1600));
        let jpg = std::fs::read(scratch.path().join("poster.jpg"))?;
        assert_eq!(jpg.get(..2), Some(&[0xff, 0xd8][..]));
        // SOF0, segment length, precision, height and width, all big-endian.
        assert!(
            jpg.windows(9)
                .any(|b| b == [0xff, 0xc0, 0, 17, 8, 1, 64, 2, 128])
        );
        Ok(())
    }

    #[test]
    fn rejects_active_embedded_or_external_content() {
        for body in [
            "<script/>",
            "<foreignObject/>",
            "<image href='other.svg'/>",
            "<use href='other.svg#mark'/>",
            "<g onload='x'/>",
        ] {
            let svg = format!("<svg xmlns='http://www.w3.org/2000/svg'>{body}</svg>");
            assert!(document(&svg).is_err(), "{body}");
        }
        assert!(document("<!DOCTYPE svg><svg xmlns='http://www.w3.org/2000/svg'/>").is_err());
    }
}
