//! Draws the island and its moon with Direct2D. The live window and the
//! off-screen PNG use the same code, so the picture is what the screen shows.

use crate::ink::CompanionState;
use crate::motion::{OrbAnimator, OrbFrame, Rgb};
use crate::tokens::{BG_SURFACE, BORDER_SUBTLE, TEXT_PRIMARY, TEXT_SECONDARY};
use crate::widgets::{
    open_size, text_budgets, Glyph, Mark, StatusPill, Tone, MOON_SLOT, PAD, PAD_Y, PILL_H,
    PILL_TOP, SHADOW, SIGN_SLOT, TEXT_LEFT,
};
use std::path::Path;
use windows::core::{w, Interface, HSTRING};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1RenderTarget, ID2D1SolidColorBrush,
    D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Radius of the moon in the island.
pub(crate) const ORB_RADIUS: f32 = 10.0;
/// Space between two blocks of text.
const BLOCK_GAP: f32 = 4.0;

pub(crate) fn dwrite() -> windows::core::Result<IDWriteFactory> {
    // SAFETY: a plain factory call.
    unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
}

/// Text that wraps at `max_w` DIP, with its width and height.
pub(crate) fn text_layout(
    dwrite: &IDWriteFactory,
    text: &str,
    size: f32,
    weight: DWRITE_FONT_WEIGHT,
    max_w: f32,
) -> Option<(IDWriteTextLayout, f32, f32)> {
    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: DirectWrite calls with values that live through them.
    unsafe {
        let format = dwrite
            .CreateTextFormat(
                // Windows 10 has no "Variable" family and then uses its own.
                w!("Segoe UI Variable Text"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                &HSTRING::from("en-us"),
            )
            .ok()?;
        // A word longer than the line, such as an address, breaks too.
        format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP).ok()?;
        let layout = dwrite
            .CreateTextLayout(&wide, &format, max_w, f32::MAX / 2.0)
            .ok()?;
        let mut m = DWRITE_TEXT_METRICS::default();
        layout.GetMetrics(&mut m).ok()?;
        Some((layout, m.width.ceil(), m.height.ceil()))
    }
}

/// The height of the first line: the moon and the sign stand beside it.
fn first_line(layout: &IDWriteTextLayout) -> f32 {
    let mut lines = [DWRITE_LINE_METRICS::default(); 64];
    let mut count = 0;
    // SAFETY: the array and the count live through the call. A longer text
    // only reports that the array is too small, after the count.
    let found = unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count) };
    match found {
        Ok(()) if count > 0 => lines[0].height,
        _ => 20.0,
    }
}

/// One block of text, ready to draw.
pub(crate) struct Block {
    pub layout: IDWriteTextLayout,
    /// From the top of the text area.
    pub y: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub width: f32,
    #[cfg_attr(not(test), allow(dead_code))]
    pub height: f32,
    pub tone: Tone,
}

/// The island as it will be when it has stopped growing.
pub(crate) struct Scene {
    pub size: (f32, f32),
    pub blocks: Vec<Block>,
    /// From the top of the island to the middle of the first line.
    pub first_line_y: f32,
}

/// Measure the text and give the island its size. `screen` is in DIP.
pub(crate) fn lay_out(dwrite: &IDWriteFactory, pill: &StatusPill, screen: (f32, f32)) -> Scene {
    let small = || {
        let size = pill.small_size();
        Scene {
            size,
            blocks: Vec::new(),
            first_line_y: size.1 * 0.5,
        }
    };
    if !pill.is_open() {
        return small();
    }
    let lines = pill.lines();
    let tallest = screen.1 * 0.4;
    let budgets = text_budgets(screen.0);
    for (n, &(max_w, font)) in budgets.iter().enumerate() {
        let mut blocks = Vec::new();
        let (mut y, mut width) = (0.0_f32, 0.0_f32);
        for (tone, text) in &lines {
            let size = match tone {
                Tone::Main => font,
                Tone::Quiet => (font - 2.0).max(10.0),
            };
            let Some((layout, w, h)) =
                text_layout(dwrite, text, size, DWRITE_FONT_WEIGHT_NORMAL, max_w)
            else {
                continue;
            };
            blocks.push(Block {
                layout,
                y,
                width: w,
                height: h,
                tone: *tone,
            });
            y += h + BLOCK_GAP;
            width = width.max(w);
        }
        let Some(first) = blocks.first() else {
            return small();
        };
        let text_h = y - BLOCK_GAP;
        let size = open_size(width, text_h, screen.0);
        if size.1 > tallest && n + 1 < budgets.len() {
            continue;
        }
        // Short text stands in the middle of the lowest island.
        let top = ((size.1 - text_h) * 0.5).floor();
        let first_line_y = top + first_line(&first.layout) * 0.5;
        for block in &mut blocks {
            block.y += top - PAD_Y;
        }
        return Scene {
            size,
            blocks,
            first_line_y,
        };
    }
    small()
}

/// How the island looks in one frame.
pub(crate) struct Look {
    /// The size now, on the way to the size of the scene.
    pub size: (f32, f32),
    /// The middle of the island and its top edge, in DIP.
    pub at: (f32, f32),
    /// Screen pixels in one DIP.
    pub scale: f32,
    pub text_alpha: f32,
    /// `None` while the moon flies.
    pub moon: Option<OrbFrame>,
}

/// Draw the island. The answer is the middle of the moon.
pub(crate) unsafe fn draw_island(
    rt: &ID2D1RenderTarget,
    scene: &Scene,
    pill: &StatusPill,
    look: &Look,
) -> (f32, f32) {
    // Edges on whole pixels stay sharp.
    let snap = |v: f32| (v * look.scale).round() / look.scale;
    let (w, h) = (snap(look.size.0), snap(look.size.1));
    let (x, y) = (snap(look.at.0 - w * 0.5), snap(look.at.1));
    let radius = (h * 0.5).min(20.0);
    let round = |grow: f32, down: f32| D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: x - grow,
            top: y - grow + down,
            right: x + w + grow,
            bottom: y + h + grow + down,
        },
        radiusX: radius + grow,
        radiusY: radius + grow,
    };
    // A soft shadow. Many faint layers, so that no step of it shows.
    if let Some(b) = brush(rt, color("#000000", 0.022)) {
        for grow in (1..=10).rev() {
            rt.FillRoundedRectangle(&round(grow as f32, 3.0), &b);
        }
    }
    if let Some(b) = brush(rt, color(BG_SURFACE, 1.0)) {
        rt.FillRoundedRectangle(&round(0.0, 0.0), &b);
    }
    // While the person must act, the whole edge has that color.
    let waits = pill.state == CompanionState::Waiting;
    let edge = if waits {
        pill.state.color()
    } else {
        BORDER_SUBTLE
    };
    let px = if waits { 2.0 } else { 1.0 };
    let line = (px * look.scale).round().max(1.0) / look.scale;
    if let Some(b) = brush(rt, color(edge, 1.0)) {
        rt.DrawRoundedRectangle(&round(-line * 0.5, 0.0), &b, line, None);
    }

    let small = pill.small_size().0;
    let open = if scene.blocks.is_empty() || scene.size.0 <= small {
        0.0
    } else {
        ((w - small) / (scene.size.0 - small)).clamp(0.0, 1.0)
    };
    let lerp = |a: f32, b: f32| a + (b - a) * open;
    let line_y = scene.first_line_y.min(h * 0.5_f32.max(open));
    let cy = y + lerp(h * 0.5, line_y);
    // At rest only the moon shows, in the middle. Else the moon is at the left
    // end and the sign at the right end.
    let resting = open == 0.0 && w < 60.0;
    // Else it is in the middle of the round left end, with room on all sides.
    let small_cx = if resting { w * 0.5 } else { h * 0.5 };
    let cx = x + lerp(small_cx, PAD + MOON_SLOT * 0.5);
    if !resting {
        let sign_x = x + w - lerp(20.0, PAD + SIGN_SLOT * 0.5);
        draw_glyph(
            rt,
            Glyph::for_state(pill.state),
            pill.state.color(),
            (sign_x, cy),
            (h / PILL_H).min(1.0),
        );
    }
    if let Some(frame) = look.moon {
        let small_moon = (h / PILL_H).clamp(0.6, 1.0) * if resting { 1.0 } else { 0.8 };
        let grown = lerp(small_moon, 1.0);
        // Its rings stay away from the edge of the island and from the text.
        let reach = lerp(h * 0.5 - 4.0, MOON_SLOT * 0.5 + 2.0).max(ORB_RADIUS * grown + 0.8);
        draw_orb(rt, pill.state, frame, (cx, cy), ORB_RADIUS * grown, reach);
    }
    if open > 0.0 && look.text_alpha > 0.0 {
        // The text stays in its final place and the growing island uncovers it.
        let left = snap(look.at.0 - scene.size.0 * 0.5) + TEXT_LEFT;
        rt.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
        for block in &scene.blocks {
            let hex = match block.tone {
                Tone::Main => TEXT_PRIMARY,
                Tone::Quiet => TEXT_SECONDARY,
            };
            if let Some(b) = brush(rt, color(hex, look.text_alpha)) {
                rt.DrawTextLayout(
                    D2D_POINT_2F {
                        x: left,
                        y: y + snap(PAD_Y + block.y),
                    },
                    &block.layout,
                    &b,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
            }
        }
        rt.PopAxisAlignedClip();
    }
    (cx, cy)
}

pub(crate) fn color(hex: &str, alpha: f32) -> D2D1_COLOR_F {
    let h = hex.trim_start_matches('#');
    let parse = |s: &str| f32::from(u8::from_str_radix(s, 16).unwrap_or(255)) / 255.0;
    D2D1_COLOR_F {
        r: parse(h.get(0..2).unwrap_or("ff")),
        g: parse(h.get(2..4).unwrap_or("ff")),
        b: parse(h.get(4..6).unwrap_or("ff")),
        a: alpha,
    }
}

fn rgb_color(c: Rgb, alpha: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: alpha,
    }
}

pub(crate) unsafe fn brush(
    rt: &ID2D1RenderTarget,
    c: D2D1_COLOR_F,
) -> Option<ID2D1SolidColorBrush> {
    rt.CreateSolidColorBrush(&c, None).ok()
}

pub(crate) fn disc(x: f32, y: f32, r: f32) -> D2D1_ELLIPSE {
    D2D1_ELLIPSE {
        point: D2D_POINT_2F { x, y },
        radiusX: r,
        radiusY: r,
    }
}

/// The moon of the state at `(x, y)` with radius `r` before the animation. Its
/// rings go no farther than `reach`.
pub(crate) unsafe fn draw_orb(
    rt: &ID2D1RenderTarget,
    state: CompanionState,
    frame: OrbFrame,
    (x, y): (f32, f32),
    r: f32,
    reach: f32,
) {
    let (cx, cy) = (x + frame.offset_x, y + frame.offset_y);
    let k = r / ORB_RADIUS;
    let r = r * frame.radius_scale;
    let ring = |radius: f32, alpha: f32, width: f32| {
        if let Some(b) = brush(rt, rgb_color(frame.color, alpha)) {
            rt.DrawEllipse(&disc(cx, cy, radius.min(reach)), &b, width, None);
        }
    };
    // Trailing / transition shockwave ring, then the soft state ring.
    if frame.trail_alpha > 0.0 {
        ring(r + frame.trail_radius * k, frame.trail_alpha, 1.5);
    }
    if frame.ring_alpha > 0.0 {
        ring(r + frame.ring_radius * k, frame.ring_alpha, 2.0);
    }
    // Spinner arc for Thinking / Working.
    if frame.arc_alpha > 0.0 && frame.arc_sweep > 0.0 {
        if let Some(b) = brush(rt, rgb_color(frame.color, frame.arc_alpha)) {
            let ar = (r + 4.0 * k).min(reach);
            let segments = 24;
            let at = |i: i32| {
                let a = frame.arc_angle + frame.arc_sweep * i as f32 / segments as f32;
                D2D_POINT_2F {
                    x: cx + ar * a.cos(),
                    y: cy + ar * a.sin(),
                }
            };
            for i in 1..=segments {
                rt.DrawLine(at(i - 1), at(i), &b, 2.0, None);
            }
        }
    }
    // Blue glow, strongest while Blue Moon listens.
    let glow = if state == CompanionState::Listening {
        0.20
    } else {
        0.10
    };
    for (grow, alpha) in [(5.0, glow * 0.4), (3.0, glow * 0.7), (1.5, glow)] {
        if let Some(b) = brush(rt, rgb_color(frame.color, alpha)) {
            rt.FillEllipse(&disc(cx, cy, r + grow * k), &b);
        }
    }
    // The Moon, drawn in dots. The phase dims the dots in shadow.
    if let Some(b) = brush(rt, color(BG_SURFACE, 1.0)) {
        rt.FillEllipse(&disc(cx, cy, r), &b);
        let shadow = moon_shadow(state);
        for &(dx, dy, v, d) in crate::moon_dots::DOTS {
            b.SetColor(&dot_color(state, v, in_shadow(dx, dy, shadow)));
            rt.FillEllipse(&disc(cx + r * dx, cy + r * dy, r * d), &b);
        }
    }
    // A thin outline in the state color.
    ring(r + 0.8, 0.75, 1.0);
}

/// Is this dot behind the shadow disc? Coordinates are in moon radii.
fn in_shadow(x: f32, y: f32, shift: Option<f32>) -> bool {
    shift.is_some_and(|s| (x - s).hypot(y + 0.18) < 1.0)
}

/// Sea dots are deep blue, highland dots near white. Error turns them rose.
fn dot_color(state: CompanionState, v: f32, shadowed: bool) -> D2D1_COLOR_F {
    let (dark, mid, light) = match state {
        CompanionState::Error => (0xA8_3A_58, 0xFF_6B_87, 0xFF_E4_EA),
        CompanionState::Waiting => (0x9A_62_00, 0xFF_C8_57, 0xFF_F3_D6),
        _ => (0x2F_62_BE, 0x6F_A8_FF, 0xF6_F9_FF),
    };
    let (from, to, t) = if v < 0.55 {
        (dark, mid, v / 0.55)
    } else {
        (mid, light, (v - 0.55) / 0.45)
    };
    let mix = |shift: u32| {
        let (a, b) = ((from >> shift) & 0xFF, (to >> shift) & 0xFF);
        (a as f32 + (b as f32 - a as f32) * t) / 255.0
    };
    D2D1_COLOR_F {
        r: mix(16),
        g: mix(8),
        b: mix(0),
        a: if shadowed { 0.16 } else { 1.0 },
    }
}

/// How far the shadow sits from the moon center, in radii. `None` is full.
fn moon_shadow(state: CompanionState) -> Option<f32> {
    match state {
        CompanionState::Idle => Some(0.55),
        CompanionState::Paused => Some(0.35),
        CompanionState::Thinking => Some(1.0),
        CompanionState::Working => Some(1.45),
        CompanionState::Listening
        | CompanionState::Done
        | CompanionState::Error
        | CompanionState::Waiting => None,
    }
}

unsafe fn draw_glyph(
    rt: &ID2D1RenderTarget,
    glyph: Glyph,
    hex: &str,
    (cx, cy): (f32, f32),
    k: f32,
) {
    let Some(b) = brush(rt, color(hex, 1.0)) else {
        return;
    };
    let at = |x: f32, y: f32| D2D_POINT_2F {
        x: cx + x * k,
        y: cy + y * k,
    };
    // Round ends, so the joins of a sign show no notch on a sharp screen.
    let ends = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        ..Default::default()
    };
    let round = rt
        .GetFactory()
        .and_then(|f| f.CreateStrokeStyle(&ends, None))
        .ok();
    for mark in glyph.marks() {
        match *mark {
            Mark::Line(x1, y1, x2, y2, width) => {
                rt.DrawLine(at(x1, y1), at(x2, y2), &b, width * k, round.as_ref());
            }
            Mark::Dot(x, y, r) => {
                let p = at(x, y);
                rt.FillEllipse(&disc(p.x, p.y, r * k), &b);
            }
        }
    }
}

/// A Direct2D target description with transparency, at `dpi`.
pub(crate) fn alpha_target(dpi: f32) -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: dpi,
        dpiY: dpi,
        usage: Default::default(),
        minLevel: Default::default(),
    }
}

/// Text on a see-through ground cannot use colored sub-pixels.
pub(crate) unsafe fn start_frame(rt: &ID2D1RenderTarget, clear: D2D1_COLOR_F) {
    rt.BeginDraw();
    rt.SetTransform(&Matrix3x2::identity());
    rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
    rt.Clear(Some(&clear));
}

/// Draw each of these, one below the other, on a light ground, into a PNG of
/// `scale` screen pixels for each DIP. `screen` is the monitor in pixels.
/// Nothing shows on the desktop. The answer is the size of the picture.
pub fn render_png(
    pills: &[StatusPill],
    scale: f32,
    screen: (u32, u32),
    path: &Path,
) -> Result<(u32, u32), String> {
    let screen = (screen.0 as f32 / scale, screen.1 as f32 / scale);
    let dwrite = dwrite().map_err(|e| e.to_string())?;
    let scenes: Vec<Scene> = pills.iter().map(|p| lay_out(&dwrite, p, screen)).collect();
    let row = |s: &Scene| PILL_TOP + s.size.1 + SHADOW;
    let wide = scenes.iter().map(|s| s.size.0).fold(0.0, f32::max) + 2.0 * SHADOW;
    let high: f32 = scenes.iter().map(row).sum();
    let size = (
        (wide * scale).ceil() as u32,
        (high * scale).ceil().max(1.0) as u32,
    );
    picture(size, path, |factory, bitmap| {
        // SAFETY: Direct2D calls on this thread; the bitmap outlives them.
        unsafe {
            let rt = factory.CreateWicBitmapRenderTarget(bitmap, &alpha_target(96.0 * scale))?;
            start_frame(&rt, color("#C9D1DE", 1.0));
            let mut top = 0.0;
            for (pill, scene) in pills.iter().zip(&scenes) {
                let mut animator = OrbAnimator::new(CompanionState::Idle, 0);
                animator.set_state(pill.state, 0);
                let look = Look {
                    size: scene.size,
                    at: (wide * 0.5, top + PILL_TOP),
                    scale,
                    text_alpha: 1.0,
                    moon: Some(animator.frame(700, true)),
                };
                draw_island(&rt, scene, pill, &look);
                top += row(scene);
            }
            rt.EndDraw(None, None)
        }
    })
    .map_err(|e| e.to_string())?;
    Ok(size)
}

/// Let `draw` paint a bitmap, then save it as a PNG.
fn picture(
    (width, height): (u32, u32),
    path: &Path,
    draw: impl FnOnce(
        &ID2D1Factory,
        &windows::Win32::Graphics::Imaging::IWICBitmap,
    ) -> windows::core::Result<()>,
) -> windows::core::Result<()> {
    use windows::Win32::Foundation::GENERIC_WRITE;
    use windows::Win32::Graphics::Imaging::{
        CLSID_WICImagingFactory, GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA,
        GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad,
        WICBitmapEncoderNoCache,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    // SAFETY: COM calls on this thread. COM stays on for the thread.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let wic: IWICImagingFactory =
            CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
        let bitmap = wic.CreateBitmap(
            width,
            height,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapCacheOnLoad,
        )?;
        let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
        draw(&factory, &bitmap)?;

        let stream = wic.CreateStream()?;
        stream.InitializeFromFilename(&HSTRING::from(path), GENERIC_WRITE.0)?;
        let encoder = wic.CreateEncoder(&GUID_ContainerFormatPng, std::ptr::null())?;
        encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
        let mut frame = None;
        let mut options = None;
        encoder.CreateNewFrame(&mut frame, &mut options)?;
        let Some(frame) = frame else {
            return Err(windows::core::Error::from_win32());
        };
        frame.Initialize(options.as_ref())?;
        frame.SetSize(width, height)?;
        // The ground is solid, so straight and premultiplied are the same.
        let mut format = GUID_WICPixelFormat32bppBGRA;
        frame.SetPixelFormat(&mut format)?;
        frame.WriteSource(
            &bitmap.cast::<windows::Win32::Graphics::Imaging::IWICBitmapSource>()?,
            std::ptr::null(),
        )?;
        frame.Commit()?;
        encoder.Commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pill(state: CompanionState, heard: &str, detail: &str) -> StatusPill {
        let mut pill = StatusPill::new(state, detail);
        pill.heard = heard.into();
        pill.peek = true;
        pill
    }

    /// Every block is inside the island, and the island is on the screen.
    fn assert_fits(pill: &StatusPill, screen: (f32, f32)) {
        let scene = lay_out(&dwrite().unwrap(), pill, screen);
        let (w, h) = scene.size;
        assert!(w <= screen.0 && h <= screen.1, "{w}x{h} on {screen:?}");
        assert_eq!(scene.blocks.len(), pill.lines().len());
        for (block, (_, text)) in scene.blocks.iter().zip(pill.lines()) {
            assert!(TEXT_LEFT + block.width <= w, "{text}");
            let bottom = PAD_Y + block.y + block.height;
            assert!(
                PAD_Y + block.y >= 0.0 && bottom <= h,
                "{text}: {bottom} {h}"
            );
            // All the words are in the layout: nothing was cut to fit.
            let mut laid = 0;
            let mut lines = vec![DWRITE_LINE_METRICS::default(); 512];
            // SAFETY: the vector and the count live through the call.
            unsafe { block.layout.GetLineMetrics(Some(&mut lines), &mut laid) }.unwrap();
            let chars: u32 = lines[..laid as usize].iter().map(|l| l.length).sum();
            assert_eq!(chars as usize, text.encode_utf16().count(), "{text}");
        }
    }

    #[test]
    fn no_text_is_cut_at_any_scale() {
        let sentence = "Open the sales report from last month, copy the total of each \
            region into a new sheet, sort the rows from high to low, and then save it. "
            .repeat(3);
        let address = format!("Open accounts.example.com.{}.ru/signin?", "x".repeat(200));
        // 1920x1080 at 100, 125 and 150 percent; 3840x2160 at 200 and 300.
        for screen in [
            (1920.0, 1080.0),
            (1536.0, 864.0),
            (1280.0, 720.0),
            (640.0, 360.0),
        ] {
            for text in ["Done", sentence.as_str(), address.as_str()] {
                assert_fits(&pill(CompanionState::Working, "", text), screen);
                assert_fits(&pill(CompanionState::Done, &sentence, text), screen);
            }
        }
    }

    #[test]
    fn a_small_text_makes_a_small_island_and_no_text_a_smaller_one() {
        let dwrite = dwrite().unwrap();
        let screen = (1920.0, 1080.0);
        let done = lay_out(&dwrite, &pill(CompanionState::Done, "", "Saved"), screen);
        assert_eq!(
            done.size,
            (crate::widgets::OPEN_MIN_W, crate::widgets::OPEN_MIN_H)
        );
        let quiet = lay_out(&dwrite, &pill(CompanionState::Listening, "", ""), screen);
        assert!(quiet.blocks.is_empty() && quiet.size.1 < done.size.1);
    }

    #[test]
    fn phases_light_a_different_part_of_the_dot_moon() {
        let lit = |state| {
            let shift = moon_shadow(state);
            crate::moon_dots::DOTS
                .iter()
                .filter(|(x, y, ..)| !in_shadow(*x, *y, shift))
                .count()
        };
        let full = crate::moon_dots::DOTS.len();
        assert_eq!(lit(CompanionState::Listening), full);
        let rest = lit(CompanionState::Idle);
        let thinking = lit(CompanionState::Thinking);
        let working = lit(CompanionState::Working);
        assert!(rest > 0 && rest < thinking && thinking < working && working < full);
    }

    #[test]
    fn a_picture_of_the_island_can_be_made_off_screen() {
        let path = std::env::temp_dir().join(format!("bluemoon-island-{}.png", std::process::id()));
        let small = [pill(CompanionState::Done, "", "Saved")];
        let (w, h) = render_png(&small, 2.0, (3840, 2160), &path).unwrap();
        assert_eq!(w, (crate::widgets::OPEN_MIN_W as u32 + 40) * 2);
        assert!(h > 80 && std::fs::read(&path).unwrap().starts_with(b"\x89PNG"));
        let _ = std::fs::remove_file(path);
    }
}
