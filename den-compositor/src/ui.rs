//! Drawing helpers for Den's own UI (overview, Alt+Tab): rounded boxes, text labels and live
//! window thumbnails.

use std::{cell::RefCell, collections::HashMap};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::WaylandSurfaceRenderElement,
                utils::{CropRenderElement, RescaleRenderElement},
                AsRenderElements, Kind,
            },
            gles::{element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName, UniformType, UniformValue},
        },
    },
    desktop::Window,
    utils::{Logical, Point, Rectangle, Scale, Size, Transform},
};

use crate::render::DenElement;

pub const ACCENT: [f32; 4] = [0x6f as f32 / 255.0, 0xbf as f32 / 255.0, 0x9a as f32 / 255.0, 1.0];
pub const FG: [u8; 3] = [0xec, 0xef, 0xed];
pub const DARK: [u8; 3] = [0x0d, 0x21, 0x1d];

/// Straight (not premultiplied) RGBA from 8-bit channels and an opacity.
pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> [f32; 4] {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, a]
}

pub const CLEAR: [f32; 4] = [0.0; 4];

/// fill, border, border width, radius, blur, scale, alpha: what a `rect_in` box looks like.
type RectKey = ([f32; 4], [f32; 4], f32, f32, f32, f64, f32);
pub type Cached = Option<(RectKey, PixelShaderElement)>;

/// Signed-distance rounded rectangle with an inner border, anti-aliased; `blur` > 1 softens the edge into a shadow.
const SHADER: &str = r#"
precision mediump float;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform float alpha;
uniform vec2 size;
varying vec2 v_coords;
uniform vec4 fill;
uniform vec4 border;
uniform float radius;
uniform float border_width;
uniform float blur;

float rounded_box(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - half_size + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 p = v_coords * size - size * 0.5;
    float d = rounded_box(p, size * 0.5, min(radius, min(size.x, size.y) * 0.5));
    float outer = clamp((0.5 - d) / blur, 0.0, 1.0);
    float inner = clamp(0.5 - d - border_width, 0.0, 1.0);
    vec4 color = mix(border, fill, inner) * outer;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color * alpha;
}
"#;

#[derive(Clone)]
pub struct Ui {
    shader: GlesPixelProgram,
    /// The screen's scale: positions and sizes stay logical, pixels follow this.
    scale: f64,
    /// Opacity of everything drawn.
    alpha: f32,
}

impl Ui {
    pub fn new(renderer: &mut GlesRenderer) -> Self {
        let uniforms = [
            UniformName::new("fill", UniformType::_4f),
            UniformName::new("border", UniformType::_4f),
            UniformName::new("radius", UniformType::_1f),
            UniformName::new("border_width", UniformType::_1f),
            UniformName::new("blur", UniformType::_1f),
        ];
        let shader = renderer.compile_custom_pixel_shader(SHADER, &uniforms).expect("rounded-box shader compiles");
        Self { shader, scale: 1.0, alpha: 1.0 }
    }

    /// The same helpers, drawing for a screen at `scale`.
    pub fn at_scale(&self, scale: f64) -> Self {
        Self { scale, ..self.clone() }
    }

    /// The same helpers, drawing at `alpha` opacity.
    pub fn with_alpha(&self, alpha: f32) -> Self {
        Self { alpha, ..self.clone() }
    }

    /// A rounded box. `border` is drawn inside the area, `border_w` wide.
    pub fn rect(&self, area: Rectangle<i32, Logical>, fill: [f32; 4], border: [f32; 4], border_w: f32, radius: f32) -> DenElement {
        let uniforms = self.uniforms(&(fill, border, border_w, radius, 0.0, self.scale, self.alpha));
        DenElement::Shader(PixelShaderElement::new(self.shader.clone(), area, None, 1.0, uniforms, Kind::Unspecified))
    }

    /// A rounded box with a soft edge `blur` wide (0: crisp), kept in `slot` across frames so damage tracking
    /// sees one element that changes only when its look does (`rect` makes a new one each frame).
    #[allow(clippy::too_many_arguments)]
    pub fn rect_in(&self, slot: &mut Cached, area: Rectangle<i32, Logical>, fill: [f32; 4], border: [f32; 4], border_w: f32, radius: f32, blur: f32) -> DenElement {
        let key = (fill, border, border_w, radius, blur, self.scale, self.alpha);
        match slot {
            Some((k, e)) => {
                e.resize(area, None);
                if *k != key {
                    e.update_uniforms(self.uniforms(&key));
                    *k = key;
                }
            }
            None => *slot = Some((key, PixelShaderElement::new(self.shader.clone(), area, None, 1.0, self.uniforms(&key), Kind::Unspecified))),
        }
        DenElement::Shader(slot.as_ref().expect("filled above").1.clone())
    }

    fn uniforms(&self, &(fill, border, border_w, radius, blur, scale, alpha): &RectKey) -> Vec<Uniform<'static>> {
        let premul = |[r, g, b, a]: [f32; 4]| {
            let a = a * alpha;
            UniformValue::_4f(r * a, g * a, b * a, a)
        };
        let px = |v: f32| UniformValue::_1f(v * scale as f32); // the shader works in physical pixels
        vec![
            Uniform::new("fill", premul(fill)),
            Uniform::new("border", premul(border)),
            Uniform::new("radius", px(radius)),
            Uniform::new("border_width", px(border_w)),
            Uniform::new("blur", UniformValue::_1f((blur * scale as f32).max(1.0))),
        ]
    }

    /// A line of text, rasterised at this screen's pixel size and cached by content.
    pub fn label(&self, text: &str, px: f32, color: [u8; 3], max_w: i32) -> Option<Label> {
        label(text, px, color, max_w, self.scale as f32)
    }

    pub fn draw_label(&self, renderer: &mut GlesRenderer, label: &Label, at: Point<i32, Logical>) -> Option<DenElement> {
        let pos = at.to_f64().to_physical(self.scale);
        // The whole buffer as source: without it smithay samples only `size` of it, a quarter at 200%.
        let src = Rectangle::from_size(Size::from((label.px.0 as f64, label.px.1 as f64)));
        MemoryRenderBufferRenderElement::from_buffer(renderer, pos, &label.buffer, Some(self.alpha), Some(src), Some(label.size), Kind::Unspecified)
            .ok()
            .map(DenElement::Memory)
    }

    /// A window's live content scaled by `scale` with its top-left at `at`, optionally clipped.
    pub fn thumbnail(
        &self,
        renderer: &mut GlesRenderer,
        window: &Window,
        at: Point<i32, Logical>,
        scale: f64,
        clip: Option<Rectangle<i32, Logical>>,
    ) -> Vec<DenElement> {
        // Surface elements ignore the scale for their size, so shrink them around the surface origin.
        let origin = (at.to_f64() - window.geometry().loc.to_f64().upscale(scale)).to_physical(self.scale).to_i32_round();
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            window.render_elements(renderer, origin, Scale::from(self.scale), self.alpha);
        let elements = elements.into_iter().map(|e| RescaleRenderElement::from_element(e, origin, scale));
        match clip {
            None => elements.map(DenElement::Thumb).collect(),
            Some(clip) => elements
                .filter_map(|e| CropRenderElement::from_element(e, self.scale, clip.to_physical_precise_round(self.scale)))
                .map(DenElement::Crop)
                .collect(),
        }
    }
}

/// A rasterised line of text, cached by content.
#[derive(Clone)]
pub struct Label {
    buffer: MemoryRenderBuffer,
    /// Logical size, for layout.
    pub size: Size<i32, Logical>,
    /// Pixel size of the buffer, all of which is drawn.
    px: (i32, i32),
}

fn label(text: &str, px: f32, color: [u8; 3], max_w: i32, scale: f32) -> Option<Label> {
    type Key = (String, u32, [u8; 3], i32);
    let (px, max_w) = (px * scale, (max_w as f32 * scale) as i32);
    thread_local! {
        static CACHE: RefCell<HashMap<Key, Option<Label>>> = RefCell::new(HashMap::new());
    }
    CACHE.with_borrow_mut(|cache| {
        if cache.len() > 256 {
            cache.clear();
        }
        cache
            .entry((text.to_owned(), px.to_bits(), color, max_w))
            .or_insert_with(|| {
                let (px, w, h) = crate::text::render(text, px, color, max_w)?;
                let buffer = MemoryRenderBuffer::from_slice(&px, Fourcc::Argb8888, (w, h), 1, Transform::Normal, None);
                let logical = |v: i32| (v as f32 / scale).ceil() as i32;
                Some(Label { buffer, size: (logical(w), logical(h)).into(), px: (w, h) })
            })
            .clone()
    })
}

/// `rect` grown by `by` on every side.
pub fn grow(rect: Rectangle<i32, Logical>, by: i32) -> Rectangle<i32, Logical> {
    Rectangle::new((rect.loc.x - by, rect.loc.y - by).into(), (rect.size.w + 2 * by, rect.size.h + 2 * by).into())
}
