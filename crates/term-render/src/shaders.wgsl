struct Viewport {
    size: vec2<f32>,
}

@group(0) @binding(0)
var<uniform> viewport: Viewport;

fn to_ndc(px: vec2<f32>) -> vec4<f32> {
    let x = (px.x / viewport.size.x) * 2.0 - 1.0;
    let y = 1.0 - (px.y / viewport.size.y) * 2.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn quad_corner(idx: u32) -> vec2<f32> {
    switch idx {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(1.0, 0.0); }
        case 4u: { return vec2<f32>(1.0, 1.0); }
        default: { return vec2<f32>(0.0, 1.0); }
    }
}

fn premul(c: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(c.rgb * c.a, c.a);
}

struct ShapeIn {
    @builtin(vertex_index) vid: u32,
    @location(0) pos: vec2<f32>,
    @location(1) size: vec2<f32>,
    @location(2) p0: vec2<f32>,
    @location(3) p1: vec2<f32>,
    @location(4) fill: vec4<f32>,
    @location(5) border_color: vec4<f32>,
    @location(6) params: vec4<f32>,
}

struct ShapeOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) px: vec2<f32>,
    @location(1) p0: vec2<f32>,
    @location(2) p1: vec2<f32>,
    @location(3) fill: vec4<f32>,
    @location(4) border_color: vec4<f32>,
    @location(5) params: vec4<f32>,
}

@vertex
fn vs_shape(in: ShapeIn) -> ShapeOut {
    let px = in.pos + quad_corner(in.vid) * in.size;
    var out: ShapeOut;
    out.clip = to_ndc(px);
    out.px = px;
    out.p0 = in.p0;
    out.p1 = in.p1;
    out.fill = in.fill;
    out.border_color = in.border_color;
    out.params = in.params;
    return out;
}

fn sd_rounded_box(p: vec2<f32>, half: vec2<f32>, radius: f32) -> f32 {
    let r = min(radius, min(half.x, half.y));
    let q = abs(p) - half + vec2<f32>(r, r);
    return length(max(q, vec2<f32>(0.0, 0.0))) + min(max(q.x, q.y), 0.0) - r;
}

fn sd_segment(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let denom = dot(ba, ba);
    let h = select(0.0, clamp(dot(pa, ba) / denom, 0.0, 1.0), denom > 0.0001);
    return length(pa - ba * h);
}

@fragment
fn fs_shape(in: ShapeOut) -> @location(0) vec4<f32> {
    if in.params.z < 0.5 {
        let d = sd_rounded_box(in.px - in.p0, in.p1, in.params.x);
        let outer_a = clamp(0.5 - d, 0.0, 1.0);
        var col = premul(in.fill);
        let bw = in.params.y;
        if bw > 0.0 {
            let b_mix = clamp(0.5 + d + bw, 0.0, 1.0);
            col = mix(col, premul(in.border_color), b_mix);
        }
        return col * outer_a;
    } else {
        let d = sd_segment(in.px, in.p0, in.p1) - in.params.w;
        let a = clamp(0.5 - d, 0.0, 1.0);
        return premul(in.fill) * a;
    }
}

@group(1) @binding(0)
var tex_map: texture_2d<f32>;
@group(1) @binding(1)
var tex_sampler: sampler;

struct GlyphIn {
    @builtin(vertex_index) vid: u32,
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) is_color: f32,
}

struct GlyphOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) is_color: f32,
}

@vertex
fn vs_glyph(in: GlyphIn) -> GlyphOut {
    let c = quad_corner(in.vid);
    let px = in.rect.xy + c * in.rect.zw;
    var out: GlyphOut;
    out.clip = to_ndc(px);
    out.uv = mix(in.uv.xy, in.uv.zw, c);
    out.color = in.color;
    out.is_color = in.is_color;
    return out;
}

@fragment
fn fs_glyph(in: GlyphOut) -> @location(0) vec4<f32> {
    let sample = textureSample(tex_map, tex_sampler, in.uv);
    if in.is_color >= 0.5 {
        let a = sample.a * in.color.a;
        return vec4<f32>(sample.rgb * a, a);
    }
    let a = sample.a * in.color.a;
    return vec4<f32>(in.color.rgb * a, a);
}

struct ImageIn {
    @builtin(vertex_index) vid: u32,
    @location(0) rect: vec4<f32>,
    @location(1) opacity: f32,
}

struct ImageOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) opacity: f32,
}

@vertex
fn vs_image(in: ImageIn) -> ImageOut {
    let c = quad_corner(in.vid);
    let px = in.rect.xy + c * in.rect.zw;
    var out: ImageOut;
    out.clip = to_ndc(px);
    out.uv = c;
    out.opacity = in.opacity;
    return out;
}

@fragment
fn fs_image(in: ImageOut) -> @location(0) vec4<f32> {
    let sample = textureSample(tex_map, tex_sampler, in.uv);
    let a = sample.a * in.opacity;
    return vec4<f32>(sample.rgb * a, a);
}
