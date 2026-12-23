//! Hover, press and cursor feedback matching Flutter's Material defaults.
//!
//! Everything here is paint-only Rune state (`hover`, `press`, `press_motion`),
//! so hover and press never commit a view build. Apps can reuse the defaults
//! directly or pass their own colours to [`crate::button::ButtonStyle`].

use rune::{Color, Curve, Easing};

/// Flutter dark `ThemeData()` Material InkWell/button hover overlay:
/// `onSurface` at 8% white on dark surfaces.
pub const HOVER: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 20.0 / 255.0 };

/// Material InkWell/button pressed highlight on dark surfaces (14% white,
/// composited over the hover wash it reads ~21% like Flutter's dark
/// `highlightColor`).
pub const PRESS: Color = Color { r: 1.0, g: 1.0, b: 1.0, a: 36.0 / 255.0 };

/// Pressed highlight fade-in: 120 ms ease-out.
pub fn press_down() -> Curve {
    Curve::tween(0.12, Easing::EASE_OUT)
}

/// Pressed highlight release: 200 ms ease-out.
pub fn press_up() -> Curve {
    Curve::tween(0.2, Easing::EASE_OUT)
}

/// 120 ms hover fade for compact hover surfaces.
pub fn motion_120() -> Curve {
    Curve::tween(0.12, Easing::EASE_OUT)
}

/// 160 ms hover fade for reveal/hover surfaces.
pub fn motion_160() -> Curve {
    Curve::tween(0.16, Easing::EASE_OUT)
}

/// InkWell-style press feedback for a pressable element: the Material
/// pressed overlay plus the down/up curves. Rune handles press purely as
/// paint tracks (no view commits), skips disabled/inert elements, and under
/// Reduce Motion turns press scale/offset off and reduces these curves.
pub trait PressFeedback: Sized {
    fn pressable(self) -> Self;
}

impl PressFeedback for rune::El {
    fn pressable(self) -> Self {
        self.press(PRESS).press_motion(press_down(), press_up())
    }
}

/// Dart `Color.lerp(a, b, t)` over Rune's colour channels.
pub fn lerp_color(a: Color, b: Color, t: f32) -> Color {
    Color {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
}

/// Material state-layer button metrics: rounded corners plus the colour
/// fills used for hover/press and the resting background.
#[derive(Clone, Copy, Debug)]
pub struct ButtonStyle {
    pub radius: f32,
    pub hover: Color,
    pub press: Color,
    /// Resting background fill; `None` keeps the surface transparent.
    pub fill: Option<Color>,
}

impl ButtonStyle {
    pub const fn new(radius: f32) -> Self {
        Self { radius, hover: HOVER, press: PRESS, fill: None }
    }

    pub const fn fill(mut self, fill: Color) -> Self {
        self.fill = Some(fill);
        self
    }

    pub const fn hover(mut self, hover: Color) -> Self {
        self.hover = hover;
        self
    }

    pub const fn press(mut self, press: Color) -> Self {
        self.press = press;
        self
    }
}

fn base(key: impl Into<String>, label: impl Into<String>, style: ButtonStyle) -> rune::El {
    let el = rune::el()
        .key(key.into())
        .role("button")
        .label(label.into())
        .focusable(true)
        .radius(style.radius)
        .cursor(rune::Cursor::Pointer)
        .hover(style.hover)
        .press(style.press)
        .press_motion(press_down(), press_up());
    match style.fill {
        Some(fill) => el.fill(fill),
        None => el,
    }
}

/// A square, rounded icon button (`IconButton`-like): centered [glyph]
/// content with Material hover/press state layers and a press handler.
pub fn icon_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    glyph: rune::El,
    size: f32,
    style: ButtonStyle,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> rune::El {
    base(key, label, style)
        .size(size, size)
        .center()
        .on_press(on_press)
        .child(glyph)
}

/// A rounded text button (`TextButton`-like): [content] padded by
/// `(px, py)` with Material hover/press state layers and a press handler.
pub fn text_button<S: 'static>(
    key: impl Into<String>,
    label: impl Into<String>,
    content: rune::El,
    px: f32,
    py: f32,
    style: ButtonStyle,
    on_press: impl Fn(&mut S, &mut rune::Tx) + 'static,
) -> rune::El {
    base(key, label, style)
        .px(px)
        .py(py)
        .center()
        .on_press(on_press)
        .child(content)
}

/// A signed alpha copy of [color] (channels untouched).
fn with_alpha(color: Color, factor: f32) -> Color {
    Color { a: color.a * factor.clamp(0.0, 1.0), ..color }
}

/// Indeterminate circular progress: a tapered comet band (bright thick head
/// fading to a thin transparent tail) orbiting a faint full-ring track.
///
/// The band is a 48-segment mesh filled in the element's own buffer — no
/// stroke caps, no font glyph — rotating about the exact centre of a fixed
/// square box, so it reads as a continuous sweep rather than a spinning
/// picture. Reduced Motion holds the rest pose.
pub fn spinner(size: f32, thickness: f32, color: Color) -> rune::El {
    let size = size.max(1.0);
    let thickness = thickness.max(1.0);
    let track = with_alpha(color, 0.14);
    let body = rune::canvas_with(move |sz, _| {
        let (w, h) = (sz[0], sz[1]);
        let center = [w * 0.5, h * 0.5];
        let outer_r = (w.min(h) * 0.5 - 0.5).max(0.0);
        let mid_r = (outer_r - thickness * 0.5).max(0.0);
        let mut shape = rune::Shape::new();
        if mid_r > 0.0 && outer_r > 0.0 {
            shape = shape.stroke_path(
                &rune::shape::Path::arc(center, mid_r, 0.0, std::f32::consts::TAU),
                thickness * 0.8,
                rune::LineCap::Round,
                track,
            );
        }
        if mid_r > thickness * 0.5 {
            const SEGMENTS: usize = 48;
            let mut points = Vec::with_capacity(SEGMENTS * 6);
            let mut colors = Vec::with_capacity(SEGMENTS * 2);
            let head = -std::f32::consts::FRAC_PI_2;
            let profile = |p: f32| -> (f32, f32) {
                let rise = (p / 0.10).min(1.0);
                let fall = ((1.0 - p) / 0.90).clamp(0.0, 1.0);
                let width = thickness * (0.14 + 0.86 * rise * fall.powf(0.6));
                let alpha = color.a * (rise * fall.powf(1.35));
                (width, alpha)
            };
            let point = |angle: f32, half: f32, outward: f32| -> [f32; 2] {
                let (sin, cos) = angle.sin_cos();
                let r = mid_r + outward * half;
                [center[0] + cos * r, center[1] + sin * r]
            };
            for i in 0..SEGMENTS {
                let p0 = i as f32 / SEGMENTS as f32;
                let p1 = (i + 1) as f32 / SEGMENTS as f32;
                let (w0, a0) = profile(p0);
                let (w1, a1) = profile(p1);
                let a = head - p0 * std::f32::consts::TAU;
                let b = head - p1 * std::f32::consts::TAU;
                let in0 = point(a, w0 * 0.5, -1.0);
                let out0 = point(a, w0 * 0.5, 1.0);
                let in1 = point(b, w1 * 0.5, -1.0);
                let out1 = point(b, w1 * 0.5, 1.0);
                let paint = Color { a: (a0 + a1) * 0.5, ..color };
                points.extend_from_slice(&[in0, out0, out1, in0, out1, in1]);
                colors.push(paint);
                colors.push(paint);
            }
            shape = shape.triangles(points, colors);
        }
        shape
    })
    .w_full()
    .h_full()
    .a11y_hidden();
    rune::el()
        .size(size, size)
        .looping(rune::LoopSpec::rotation(1.1))
        .a11y_hidden()
        .child(body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime, Tx, el};

    #[derive(Default)]
    struct Btn {
        hits: u32,
    }

    fn view(_: &Btn, _: &mut rune::Cx<Btn>) -> rune::El {
        rune::row().w_full().h_full().gap(10.0)
            .child(icon_button("btn-icon", "Icon", el().key("g").w(12.0).h(12.0), 28.0, ButtonStyle::new(8.0), |s: &mut Btn, _: &mut Tx| s.hits += 1))
            .child(text_button("btn-text", "Text", rune::text("Go"), 10.0, 5.0, ButtonStyle::new(13.0).fill(rune::Color::BLACK), |s: &mut Btn, _: &mut Tx| s.hits += 10))
    }

    #[test]
    fn buttons_mount_rounded_and_press() {
        let mut rt = Runtime::new(Btn::default(), view, (200.0, 100.0), Env::new(true, 1.0));
        rt.frame(0.0);
        assert!(rt.find("btn-icon").is_some(), "icon button mounts");
        assert!(rt.find("btn-text").is_some(), "text button mounts");
        let icon = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("btn-icon")).unwrap();
        assert_eq!(icon.rect[2], 28.0);
        assert_eq!(icon.rect[3], 28.0);
        let (x, y) = rt.find("btn-icon").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.hits, 1, "icon button press fired");
        let (x, y) = rt.find("btn-text").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.hits, 11, "text button press fired");
    }

    #[test]
    fn spinner_mounts_square_centred() {
        let mut rt = Runtime::new((), |_: &(), _: &mut rune::Cx<()>| {
            rune::row().w_full().h_full().center().child(spinner(24.0, 2.5, Color::WHITE).key("spin"))
        }, (100.0, 100.0), Env::new(true, 1.0));
        rt.frame(0.0);
        let spin = rt.elements().into_iter().find(|e| e.key.as_deref() == Some("spin")).expect("spinner mounted");
        assert_eq!((spin.rect[2], spin.rect[3]), (24.0, 24.0), "square pivot box");
        assert!((spin.rect[0] + spin.rect[2] * 0.5 - 50.0).abs() < 0.01);
        assert!((spin.rect[1] + spin.rect[3] * 0.5 - 50.0).abs() < 0.01);
    }
}
