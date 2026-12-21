use base64::{engine::general_purpose::STANDARD, Engine as _};
use resvg::{tiny_skia, usvg};
use std::sync::{Arc, OnceLock};

const MAX_SVG_BYTES: usize = 2 * 1024 * 1024;
const MAX_SVG_NODES: u32 = 24_000;
const MAX_SVG_DEPTH: usize = 64;
const MAX_VIEWPORT: f32 = 16_384.0;
const MAX_WIDTH: f32 = 900.0;
const MAX_HEIGHT: f32 = 800.0;
const MAX_PNG_BYTES: usize = 384 * 1024;
const SVG_NAMESPACE: &str = "http://www.w3.org/2000/svg";

pub(super) fn rasterize(svg: &str) -> Option<String> {
    rasterize_with_budget(svg, MAX_PNG_BYTES)
}

fn rasterize_with_budget(svg: &str, max_png_bytes: usize) -> Option<String> {
    let document = safe_svg(svg)?;
    let options = usvg::Options {
        fontdb: Arc::clone(preview_fontdb()),
        font_family: "Schibsted Grotesk".to_owned(),
        image_href_resolver: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _| None),
            resolve_string: Box::new(|_, _| None),
        },
        ..Default::default()
    };
    let tree = usvg::Tree::from_xmltree(&document, &options).ok()?;
    let (width, height) = (tree.size().width(), tree.size().height());
    if !bounded_viewport(width, height) {
        return None;
    }

    let mut scale = (MAX_WIDTH / width).min(MAX_HEIGHT / height).min(1.0);
    for _ in 0..6 {
        let pixel_width = ((width * scale).ceil() as u32).clamp(1, MAX_WIDTH as u32);
        let pixel_height = ((height * scale).ceil() as u32).clamp(1, MAX_HEIGHT as u32);
        let mut pixmap = tiny_skia::Pixmap::new(pixel_width, pixel_height)?;
        pixmap.fill(tiny_skia::Color::WHITE);
        resvg::render(
            &tree,
            tiny_skia::Transform::from_scale(scale, scale),
            &mut pixmap.as_mut(),
        );
        let png = pixmap.encode_png().ok()?;
        if png.len() <= max_png_bytes {
            return Some(STANDARD.encode(png));
        }
        scale *= 0.75;
    }
    None
}

fn preview_fontdb() -> &'static Arc<usvg::fontdb::Database> {
    static FONTS: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    FONTS.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_font_data(include_bytes!("SchibstedGrotesk-Regular.ttf").to_vec());
        fonts.load_font_data(include_bytes!("JetBrainsMono-Greek.ttf").to_vec());
        fonts.set_sans_serif_family("Schibsted Grotesk");
        fonts.set_serif_family("Schibsted Grotesk");
        fonts.set_monospace_family("Schibsted Grotesk");
        Arc::new(fonts)
    })
}

fn bounded_viewport(width: f32, height: f32) -> bool {
    width > 0.0 && height > 0.0 && width <= MAX_VIEWPORT && height <= MAX_VIEWPORT
}

fn safe_svg(svg: &str) -> Option<roxmltree::Document<'_>> {
    if svg.len() > MAX_SVG_BYTES {
        return None;
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_SVG_NODES,
    };
    let document = roxmltree::Document::parse_with_options(svg, options).ok()?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" || root.tag_name().namespace() != Some(SVG_NAMESPACE) {
        return None;
    }
    if let Some(viewbox) = root.attribute("viewBox") {
        let components: Vec<_> = viewbox
            .split(|c: char| c.is_ascii_whitespace() || c == ',')
            .filter(|part| !part.is_empty())
            .map(str::parse::<f32>)
            .take(5)
            .collect();
        let [Ok(x), Ok(y), Ok(width), Ok(height)] = components.as_slice() else {
            return None;
        };
        if !x.is_finite() || !y.is_finite() || !bounded_viewport(*width, *height) {
            return None;
        }
    }
    if !document
        .descendants()
        .filter(roxmltree::Node::is_element)
        .all(safe_element)
    {
        return None;
    }
    Some(document)
}

fn safe_element(node: roxmltree::Node<'_, '_>) -> bool {
    let name = node.tag_name();
    if name.namespace() != Some(SVG_NAMESPACE)
        || !matches!(
            name.name(),
            "svg"
                | "g"
                | "defs"
                | "a"
                | "title"
                | "desc"
                | "path"
                | "rect"
                | "circle"
                | "ellipse"
                | "line"
                | "polyline"
                | "polygon"
                | "text"
                | "tspan"
                | "clipPath"
                | "linearGradient"
                | "radialGradient"
                | "stop"
        )
        || (name.name() == "svg" && node.parent_element().is_some())
        || node.ancestors().take(MAX_SVG_DEPTH + 1).count() > MAX_SVG_DEPTH
    {
        return false;
    }

    let in_clip = node
        .ancestors()
        .any(|ancestor| ancestor.has_tag_name((SVG_NAMESPACE, "clipPath")));
    node.attributes().all(|attr| {
        let name = attr.name();
        let value = attr.value().trim();
        if matches!(name, "href" | "src" | "filter" | "mask" | "base") || name.starts_with("on") {
            return false;
        }
        let lower = value.to_ascii_lowercase();
        if name == "style" {
            return !lower.contains("url") && !value.contains(['\\', '@']) && !value.contains("/*");
        }
        let paint_or_clip = matches!(name, "clip-path" | "fill" | "stroke");
        if paint_or_clip && (value.contains('\\') || value.contains("/*")) {
            return false;
        }
        if !lower.contains("url(") {
            return true;
        }
        if in_clip || !paint_or_clip {
            return false;
        }
        value
            .strip_prefix("url(#")
            .and_then(|target| target.strip_suffix(')'))
            .is_some_and(|target| {
                !target.is_empty()
                    && target
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SVG_NS: &str = "http://www.w3.org/2000/svg";

    fn svg(width: u32, height: u32, contents: &str) -> String {
        format!(r#"<svg xmlns="{SVG_NS}" width="{width}" height="{height}">{contents}</svg>"#)
    }

    fn preview(input: &str) -> resvg::tiny_skia::Pixmap {
        let encoded = rasterize(input).expect("an SVG preview");
        let png = STANDARD.decode(encoded).expect("valid base64");
        assert!(png.len() <= MAX_PNG_BYTES);
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        resvg::tiny_skia::Pixmap::decode_png(&png).expect("valid PNG")
    }

    #[test]
    fn rasterizes_white_background_and_text_with_the_bundled_font() {
        let png = preview(&svg(
            200,
            80,
            r#"<text x="12" y="60" font-family="sans-serif" font-size="52">Vega</text>"#,
        ));
        assert_eq!(&png.data()[..4], &[255, 255, 255, 255]);
        assert!(png.data().chunks_exact(4).any(|pixel| pixel[0] < 100));
    }

    #[test]
    fn scientific_labels_have_distinct_greek_glyphs() {
        let draw = |label| {
            preview(&svg(
                70,
                80,
                &format!(
                    r#"<text x="12" y="60" font-family="sans-serif" font-size="52">{label}</text>"#,
                ),
            ))
        };
        let alpha = draw("α");
        let beta = draw("β");
        assert!(alpha.data().chunks_exact(4).any(|pixel| pixel[0] < 100));
        assert!(beta.data().chunks_exact(4).any(|pixel| pixel[0] < 100));
        assert!(alpha.data() != beta.data());
    }

    #[test]
    fn scales_wide_and_tall_outputs_without_clipping() {
        for (width, height, expected) in [(1800, 400, (900, 200)), (400, 1600, (200, 800))] {
            let input = svg(
                width,
                height,
                &format!(r#"<rect width="{width}" height="{height}" fill="red"/>"#),
            );
            let png = preview(&input);
            assert_eq!((png.width(), png.height()), expected);
            assert_eq!(&png.data()[png.data().len() - 4..], &[255, 0, 0, 255]);
        }
    }

    #[test]
    fn downsizes_to_the_decoded_png_budget() {
        let input = svg(900, 800, r#"<rect width="900" height="800" fill="red"/>"#);
        let full = STANDARD.decode(rasterize(&input).unwrap()).unwrap();
        let budget = full.len() / 2;
        let preview = rasterize_with_budget(&input, budget).unwrap();
        let png = STANDARD.decode(preview).unwrap();
        assert!(png.len() <= budget);
        assert!(tiny_skia::Pixmap::decode_png(&png).unwrap().width() < 900);
    }

    #[test]
    fn allows_local_vega_clip_paths_and_gradients() {
        let png = preview(&svg(
            60,
            60,
            r##"<defs>
                <clipPath id="clip1"><rect width="30" height="60"/></clipPath>
                <linearGradient id="gradient_0"><stop stop-color="red"/></linearGradient>
            </defs>
            <g clip-path="url(#clip1)"><rect width="60" height="60" fill="url(#gradient_0)"/></g>"##,
        ));
        let samples = png.data().chunks_exact(4).collect::<Vec<_>>();
        assert_eq!(samples[15 + 30 * 60], &[255, 0, 0, 255]);
        assert_eq!(samples[45 + 30 * 60], &[255, 255, 255, 255]);
    }

    #[test]
    fn refuses_unbounded_or_external_svg() {
        for input in [
            "<svg",
            &svg(1_000_000, 1_000_000, ""),
            &svg(
                40,
                40,
                r#"<image href="file:///fixture.png" width="40" height="40"/>"#,
            ),
            &svg(
                40,
                40,
                r#"<image href="https://example.invalid/image.png" width="40" height="40"/>"#,
            ),
            &svg(
                40,
                40,
                r#"<image href="data:image/png;base64,iVBORw0KGgo=" width="40" height="40"/>"#,
            ),
            &svg(40, 40, r##"<use href="#fixture"/>"##),
            &svg(
                40,
                40,
                r#"<rect width="40" height="40" fill="url(&#x66;ile:///fixture.svg#p)"/>"#,
            ),
            &svg(40, 40, r#"<style>@import "file:///fixture.css";</style>"#),
            &format!(
                r#"<!DOCTYPE svg [<!ENTITY x SYSTEM "file:///fixture">]><svg xmlns="{SVG_NS}">&x;</svg>"#
            ),
            &svg(
                40,
                40,
                &format!("{}{}", "<g>".repeat(100), "</g>".repeat(100)),
            ),
            &" ".repeat(MAX_SVG_BYTES + 1),
        ] {
            assert!(rasterize(input).is_none());
        }
    }
}
