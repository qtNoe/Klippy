//! Small things that move on top of painted content. The compositor runs all of them; once
//! started they cost the program nothing. Sizes are physical pixels.
use crate::effect::Effect;
use crate::gfx::Gfx;
use crate::glass::{span, ui_color, zoom};
use smooth_shapes::color::Color;
use smooth_shapes::Rect;
use std::time::Duration;
use windows::core::*;
use windows::Graphics::Effects::IGraphicsEffectSource;
use windows::UI::Composition::*;
use windows_numerics::{Vector2, Vector3};

fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}
fn v3(x: f32, y: f32) -> Vector3 {
    Vector3 { X: x, Y: y, Z: 0.0 }
}

/// Content that is scrolled behind a window of its own and fades out at the edges of it instead of
/// being cut off. The compositor moves it and does the fading.
pub struct Port {
    pub visual: LayerVisual,
    /// Holds the content; its vertical offset is the scrolling.
    pub scroller: ContainerVisual,
}

impl Port {
    pub fn new(gfx: &Gfx) -> Result<Port> {
        let c = &gfx.compositor;
        let (visual, scroller) = (c.CreateLayerVisual()?, c.CreateContainerVisual()?);
        visual.Children()?.InsertAtTop(&scroller)?;
        Ok(Port { visual, scroller })
    }
    /// `total` is the height of the content, `soft` that of the edges.
    pub fn shape(&self, r: Rect, total: f32, soft: f32) -> Result<()> {
        let c = self.visual.Compositor()?;
        self.visual.SetOffset(v3(r.x, r.y))?;
        self.visual.SetSize(v2(r.w, r.h))?;
        let g = c.CreateLinearGradientBrush()?;
        g.SetStartPoint(v2(0.0, 0.0))?;
        g.SetEndPoint(v2(0.0, 1.0))?;
        // Nothing fades at an end that has been reached.
        let top = format!("Clamp(-s.Offset.Y, 0, {soft}) / {}", r.h);
        let bottom = format!("1 - Clamp({total} - {} + s.Offset.Y, 0, {soft}) / {}", r.h, r.h);
        for (i, (alpha, at)) in [(0.0, None), (1.0, Some(top)), (1.0, Some(bottom)), (0.0, None)].into_iter().enumerate() {
            let stop = c.CreateColorGradientStopWithOffsetAndColor((i / 3) as f32, ui_color(Color::WHITE.alpha(alpha)))?;
            if let Some(e) = at {
                let e = c.CreateExpressionAnimationWithExpression(&HSTRING::from(e))?;
                e.SetReferenceParameter(h!("s"), &self.scroller)?;
                stop.StartAnimation(h!("Offset"), &e)?;
            }
            g.ColorStops()?.Append(&stop)?;
        }
        let source = |n: &HSTRING| CompositionEffectSourceParameter::Create(n)?.cast::<IGraphicsEffectSource>();
        let b = c.CreateEffectFactory(&Effect::mask(source(h!("content"))?, source(h!("mask"))?))?.CreateBrush()?;
        b.SetSourceParameter(h!("mask"), &g)?;
        self.visual.SetEffect(&b)
    }
    /// Let `thumb` show how far it is scrolled, between `y` and `y + way`.
    pub fn tie(&self, thumb: &Visual, x: f32, y: f32, way: f32, max: f32) -> Result<()> {
        let e = self.visual.Compositor()?.CreateExpressionAnimationWithExpression(&HSTRING::from(format!("Vector3({x}, {y} + Clamp(-s.Offset.Y / {max}, 0, 1) * {way}, 0)")))?;
        e.SetReferenceParameter(h!("s"), &self.scroller)?;
        thumb.StartAnimation(h!("Offset"), &e)
    }
}

/// The blinking line in a text field.
pub struct Caret {
    pub visual: SpriteVisual,
}
impl Caret {
    pub fn new(gfx: &Gfx, col: Color) -> Result<Caret> {
        let visual = gfx.compositor.CreateSpriteVisual()?;
        visual.SetBrush(&gfx.compositor.CreateColorBrushWithColor(ui_color(col))?)?;
        Ok(Caret { visual })
    }
    /// Every move starts the blink over, so it is always visible while typing.
    pub fn place(&self, r: Rect) -> Result<()> {
        self.visual.SetOffset(v3(r.x.round(), r.y.round()))?;
        self.visual.SetSize(v2(r.w.max(1.0).round(), r.h.round()))?;
        let c = self.visual.Compositor()?;
        let a = c.CreateScalarKeyFrameAnimation()?;
        let step = c.CreateStepEasingFunctionWithStepCount(1)?;
        a.InsertKeyFrame(0.0, 1.0)?;
        a.InsertKeyFrameWithEasingFunction(0.5, 0.0, &step)?;
        a.InsertKeyFrameWithEasingFunction(1.0, 1.0, &step)?;
        a.SetDuration(span(Duration::from_millis(1060)))?;
        a.SetIterationBehavior(AnimationIterationBehavior::Forever)?;
        self.visual.StartAnimation(h!("Opacity"), &a)
    }
}

/// Round light, fading towards its rim.
fn light(c: &Compositor, col: Color) -> Result<CompositionRadialGradientBrush> {
    let b = c.CreateRadialGradientBrush()?;
    for (at, k) in [(0.0, 1.0), (0.35, 0.62), (0.7, 0.18), (1.0, 0.0)] {
        b.ColorStops()?.Append(&c.CreateColorGradientStopWithOffsetAndColor(at, ui_color(col.alpha(col.a * k)))?)?;
    }
    Ok(b)
}

/// Light that spreads from the point of a click inside a rounded place. Stays for `time`.
pub fn bloom(gfx: &Gfx, r: Rect, radius: f32, at: (f32, f32), col: Color, time: Duration) -> Result<ContainerVisual> {
    let c = &gfx.compositor;
    let spot = c.CreateContainerVisual()?;
    spot.SetOffset(Vector3 { X: r.x, Y: r.y, Z: 0.0 })?;
    spot.SetSize(Vector2 { X: r.w, Y: r.h })?;
    let geo = c.CreateRoundedRectangleGeometry()?;
    geo.SetSize(Vector2 { X: r.w, Y: r.h })?;
    let q = radius.min(r.w / 2.0).min(r.h / 2.0);
    geo.SetCornerRadius(Vector2 { X: q, Y: q })?;
    spot.SetClip(&c.CreateGeometricClipWithGeometry(&geo)?)?;
    let (x, y) = (at.0 - r.x, at.1 - r.y);
    // As far as the furthest corner.
    let reach = x.max(r.w - x).hypot(y.max(r.h - y)) * 1.35;
    let v = c.CreateSpriteVisual()?;
    v.SetSize(Vector2 { X: reach * 2.0, Y: reach * 2.0 })?;
    v.SetOffset(Vector3 { X: x - reach, Y: y - reach, Z: 0.0 })?;
    v.SetCenterPoint(Vector3 { X: reach, Y: reach, Z: 0.0 })?;
    v.SetBrush(&light(c, col)?)?;
    spot.Children()?.InsertAtTop(&v)?;
    zoom(&v, Some(0.12), 1.0, time)?;
    shine(&v, &[(0.0, 0.7), (0.15, 1.0), (0.4, 0.75), (1.0, 0.0)], time)?;
    Ok(spot)
}
/// Brightness over time.
fn shine(v: &SpriteVisual, keys: &[(f32, f32)], time: Duration) -> Result<()> {
    let a = v.Compositor()?.CreateScalarKeyFrameAnimation()?;
    keys.iter().try_for_each(|(t, k)| a.InsertKeyFrame(*t, *k))?;
    a.SetDuration(span(time))?;
    v.StartAnimation(h!("Opacity"), &a)
}
