use iced_tiny_skia::core::renderer::{Quad, Renderer as _};
use iced_tiny_skia::core::{Border, Color, Font, Pixels, Rectangle, Shadow, Size, Vector};
use iced_tiny_skia::graphics::{Viewport, damage};
use iced_tiny_skia::{Layer, Renderer};
use tiny_skia::{Mask, Pixmap};

const SIZE: Size<u32> = Size::new(160, 120);
const VIEW: Rectangle = Rectangle {
    x: 0.0,
    y: 0.0,
    width: 160.0,
    height: 120.0,
};
const DIALOG: Rectangle = Rectangle {
    x: 32.0,
    y: 24.0,
    width: 80.0,
    height: 60.0,
};

fn scene(dialog: Option<Rectangle>) -> Renderer {
    let mut renderer = Renderer::new(Font::DEFAULT, Pixels(13.0));
    renderer.fill_quad(
        Quad {
            bounds: VIEW,
            ..Quad::default()
        },
        Color::from_rgba(0.0, 0.0, 0.0, 0.55),
    );
    if let Some(bounds) = dialog {
        renderer.fill_quad(
            Quad {
                bounds,
                border: Border {
                    radius: 4.0.into(),
                    ..Border::default()
                },
                shadow: Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.4),
                    offset: Vector::new(0.0, 8.0),
                    blur_radius: 24.0,
                },
                ..Quad::default()
            },
            Color::WHITE,
        );
    }
    renderer
}

fn render(renderer: &mut Renderer, pixels: &mut Pixmap, scale: f32, regions: &[Rectangle]) {
    let size = Size::new(pixels.width(), pixels.height());
    let mut mask = Mask::new(size.width, size.height).unwrap();
    renderer.draw(
        &mut pixels.as_mut(),
        &mut mask,
        &Viewport::with_physical_size(size, scale),
        regions,
        Color::WHITE,
    );
}

fn assert_same_pixels(expected: &Pixmap, actual: &Pixmap) {
    let mismatch = expected
        .pixels()
        .iter()
        .zip(actual.pixels())
        .position(|(a, b)| a != b);
    assert!(
        mismatch.is_none(),
        "incremental redraw changed pixel at {:?}",
        mismatch.map(|i| (i % actual.width() as usize, i / actual.width() as usize))
    );
}

#[test]
fn hover_repaints_do_not_accumulate_the_dialog_shadow() {
    for scale in [1.0, 1.3, 2.0] {
        let mut renderer = scene(Some(DIALOG));
        let mut pixels = Pixmap::new(
            (SIZE.width as f32 * scale) as u32,
            (SIZE.height as f32 * scale) as u32,
        )
        .unwrap();
        render(&mut renderer, &mut pixels, scale, &[VIEW]);
        let baseline = pixels.clone();
        // Hover feedback redraws a few controls inside the dialog. This emulates
        // partially repainted buffers without relying on pointer timing.
        for n in 0..40 {
            let inside = Rectangle {
                x: 48.0 + (n % 4) as f32,
                y: 60.0,
                width: 16.0,
                height: 12.0,
            };
            let shadow_only = Rectangle {
                x: 58.0,
                y: 88.0,
                width: 15.0,
                height: 7.0,
            };
            render(&mut renderer, &mut pixels, scale, &[inside, shadow_only]);
            assert_same_pixels(&baseline, &pixels);
        }
    }
}

#[test]
fn closing_a_dialog_repaints_where_its_shadow_used_to_be() {
    let mut open = scene(Some(DIALOG));
    let mut closed = scene(None);
    let mut pixels = Pixmap::new(SIZE.width, SIZE.height).unwrap();
    render(&mut open, &mut pixels, 1.0, &[VIEW]);
    let regions = damage::group(
        damage::diff(
            open.layers(),
            closed.layers(),
            |layer| vec![layer.bounds],
            Layer::damage,
        ),
        VIEW,
    );
    render(&mut closed, &mut pixels, 1.0, &regions);
    let mut baseline = Pixmap::new(SIZE.width, SIZE.height).unwrap();
    render(&mut closed, &mut baseline, 1.0, &[VIEW]);
    assert_same_pixels(&baseline, &pixels);
}
