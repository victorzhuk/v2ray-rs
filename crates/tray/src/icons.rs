use ksni::Icon;

const SVG_DISCONNECTED: &str = include_str!("../icons/v2ray-rs-disconnected-symbolic.svg");
const SVG_CONNECTED: &str = include_str!("../icons/v2ray-rs-connected-symbolic.svg");
const SVG_ERROR: &str = include_str!("../icons/v2ray-rs-error-symbolic.svg");

const ICON_SIZE: u32 = 22;

fn render_svg(svg_str: &str) -> Option<Icon> {
    let svg = svg_str.replace("currentColor", "#DEDDDA");

    let opts = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(&svg, &opts).ok()?;

    let size = resvg::tiny_skia::IntSize::from_wh(ICON_SIZE, ICON_SIZE)?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;

    let sx = size.width() as f32 / tree.size().width();
    let sy = size.height() as f32 / tree.size().height();
    let transform = resvg::tiny_skia::Transform::from_scale(sx, sy);

    resvg::render(&tree, transform, &mut pixmap.as_mut());

    let mut argb = Vec::with_capacity(pixmap.data().len());
    for pixel in pixmap.pixels() {
        if pixel.alpha() == 0 {
            argb.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let c = pixel.demultiply();
            argb.extend_from_slice(&[c.alpha(), c.red(), c.green(), c.blue()]);
        }
    }

    Some(Icon {
        width: size.width() as i32,
        height: size.height() as i32,
        data: argb,
    })
}

static DISCONNECTED_PIXMAP: std::sync::LazyLock<Vec<Icon>> =
    std::sync::LazyLock::new(|| render_svg(SVG_DISCONNECTED).into_iter().collect());
static CONNECTED_PIXMAP: std::sync::LazyLock<Vec<Icon>> =
    std::sync::LazyLock::new(|| render_svg(SVG_CONNECTED).into_iter().collect());
static ERROR_PIXMAP: std::sync::LazyLock<Vec<Icon>> =
    std::sync::LazyLock::new(|| render_svg(SVG_ERROR).into_iter().collect());

pub fn disconnected_pixmap() -> Vec<Icon> {
    DISCONNECTED_PIXMAP.clone()
}

pub fn connected_pixmap() -> Vec<Icon> {
    CONNECTED_PIXMAP.clone()
}

pub fn error_pixmap() -> Vec<Icon> {
    ERROR_PIXMAP.clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_svgs_render_non_empty_22x22_straight_argb32() {
        for (name, icons) in [
            ("disconnected", disconnected_pixmap()),
            ("connected", connected_pixmap()),
            ("error", error_pixmap()),
        ] {
            assert_eq!(icons.len(), 1, "{name} should produce one icon");
            let icon = &icons[0];
            assert_eq!(icon.width, ICON_SIZE as i32, "{name} width");
            assert_eq!(icon.height, ICON_SIZE as i32, "{name} height");
            assert_eq!(
                icon.data.len(),
                (ICON_SIZE * ICON_SIZE * 4) as usize,
                "{name} byte len"
            );
            let pixels = icon.data.as_chunks::<4>().0;
            assert!(
                pixels.iter().any(|&[a, ..]| a > 0),
                "{name} must contain visible pixels"
            );
            assert!(
                pixels
                    .iter()
                    .any(|&[a, r, g, b]| a > 0 && a < 255 && r.max(g).max(b) > a),
                "{name} must contain demultiplied straight-alpha edge pixels"
            );
        }
    }
}
