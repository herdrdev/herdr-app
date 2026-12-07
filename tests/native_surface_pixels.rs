//! Real WGPU readback test for `gpui::surface(ExternalFrame)`.
use gpui::{prelude::*, *};
use std::sync::Arc;

struct SurfaceTestScene {
    frame: ExternalFrame,
}

impl Render for SurfaceTestScene {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .bg(rgb(0x111111))
            .child(
                surface(self.frame.clone())
                    .object_fit(ObjectFit::Fill)
                    .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left(px(80.))
                    .top(px(30.))
                    .w(px(40.))
                    .h(px(40.))
                    .bg(rgb(0x0000ff)),
            )
    }
}

fn split_bgra_frame(surface_id: u64, generation: u64, width: u32, height: u32) -> ExternalFrame {
    let stride = width * 4;
    let mut data = vec![0u8; (stride * height) as usize];
    for y in 0..height {
        for x in 0..width {
            let i = (y * stride + x * 4) as usize;
            if x < width / 2 {
                // Red in BGRA8: [B=0, G=0, R=255, A=255]
                data[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
            } else {
                // Green in BGRA8: [B=0, G=255, R=0, A=255]
                data[i..i + 4].copy_from_slice(&[0, 255, 0, 255]);
            }
        }
    }
    ExternalFrame {
        surface_id,
        width,
        height,
        stride,
        generation,
        data: Arc::from(data),
    }
}

fn solid_bgra_frame(
    surface_id: u64,
    generation: u64,
    width: u32,
    height: u32,
    bgra: [u8; 4],
) -> ExternalFrame {
    let stride = width * 4;
    let mut data = vec![0u8; (stride * height) as usize];
    for px in data.chunks_exact_mut(4) {
        px.copy_from_slice(&bgra);
    }
    ExternalFrame {
        surface_id,
        width,
        height,
        stride,
        generation,
        data: Arc::from(data),
    }
}

fn run_checks(window: AnyWindowHandle, cx: &mut HeadlessAppContext) {
    let (image1, scale) = cx
        .update_window(window, |_, window, cx| {
            let _ = window.draw(cx);
            (
                window.render_to_image().expect("surface frame 1 readback"),
                window.scale_factor(),
            )
        })
        .unwrap();

    let proof_path = std::env::temp_dir().join("herdr-native-surface-proof.png");
    if std::env::var_os("HERDR_WRITE_PROOF").is_some() {
        image1.save(&proof_path).expect("save herdr-native-surface-proof.png");
    }

    let px_at = |x: f32, y: f32| -> (u32, u32) {
        ((x * scale).round() as u32, (y * scale).round() as u32)
    };
    let expected_dims = px_at(200., 100.);
    assert_eq!(image1.dimensions(), expected_dims);
    let (lx, ly) = px_at(30., 50.);
    let (rx, ry) = px_at(170., 50.);
    let (cx_px, cy_px) = px_at(100., 50.);
    assert_eq!(image1.get_pixel(lx, ly).0, [255, 0, 0, 255], "left surface half must be red");
    assert_eq!(image1.get_pixel(rx, ry).0, [0, 255, 0, 255], "right surface half must be green");
    assert_eq!(image1.get_pixel(cx_px, cy_px).0, [0, 0, 255, 255], "overlay div must paint above surface");

    // Frame 2: bump generation on the same surface_id to verify in-place GPU texture upload.
    window
        .downcast::<SurfaceTestScene>()
        .unwrap()
        .update(cx, |view, _window, cx| {
            view.frame = solid_bgra_frame(99, 2, 200, 100, [0, 255, 255, 255]); // Yellow
            cx.notify();
        })
        .unwrap();

    let image2 = cx
        .update_window(window, |_, window, cx| {
            let _ = window.draw(cx);
            window.render_to_image().expect("surface frame 2 readback")
        })
        .unwrap();

    assert_eq!(image2.get_pixel(lx, ly).0, [255, 255, 0, 255], "updated surface left must be yellow");
    assert_eq!(image2.get_pixel(rx, ry).0, [255, 255, 0, 255], "updated surface right must be yellow");
    assert_eq!(image2.get_pixel(cx_px, cy_px).0, [0, 0, 255, 255], "overlay div must stay above updated surface");

    println!(
        "native_surface_pixels passed: {}x{} (scale {scale}), proof={}",
        image1.width(),
        image1.height(),
        proof_path.display()
    );
}

fn main() {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_platform(true).text_system(),
        Arc::new(()),
        gpui_platform::current_headless_renderer,
    );
    let window = cx
        .open_window(size(px(200.), px(100.)), |_, cx| {
            cx.new(|_| SurfaceTestScene {
                frame: split_bgra_frame(99, 1, 200, 100),
            })
        })
        .unwrap();
    run_checks(window.into(), &mut cx);
}
