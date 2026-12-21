const PI = 3.14159265;
const RANGE = 0.4; // metres either side of the middle, as packed by tools/bake-deck.mjs
const SPINDLE = vec2f(-0.0454, -0.0005);
const AIM = vec3f(0.0, 0.08, 0.0);
const ENV_LEVELS = 5.0;
const ENV_LIGHT = 0.55;

struct Globals {
    view: mat4x4f,
    shadow: mat4x4f,
    eye: vec4f,
    accent: vec4f,
    key: vec4f, // and how far round the studio is turned
    rim: vec4f,
    lit: vec4u, // the bars of a display: the first digit, then the other four
    parts: array<mat4x4f, 8>,
}

struct Material {
    color: vec4f,
    glow: vec4f,
    metal: f32,
    rough: f32,
    bump: f32,
    kind: u32, // 0 plain, 1 vinyl, 2 table, 3 contact shadow, 4 full of holes, 5 glass, 6 a display
    coat: f32,
    coat_rough: f32,
    specular: f32,
    rainbow: f32,
}

@group(0) @binding(0) var<uniform> g: Globals;
@group(0) @binding(1) var env: texture_2d<f32>;
@group(0) @binding(2) var env_soft: texture_2d<f32>;
@group(0) @binding(3) var smooth_sampler: sampler;
@group(0) @binding(4) var shadow_map: texture_depth_2d;
@group(0) @binding(5) var shadow_sampler: sampler_comparison;
@group(1) @binding(0) var<uniform> m: Material;
@group(1) @binding(1) var normals: texture_2d<f32>;
@group(1) @binding(2) var surface: texture_2d<f32>;
@group(1) @binding(3) var paint: texture_2d<f32>;

struct In {
    @location(0) at: vec4f,
    @location(1) normal: vec4f,
    @location(2) uv: vec2f,
}

struct Out {
    @builtin(position) clip: vec4f,
    @location(0) at: vec3f,
    // Taken inside the triangle, or edges thinner than a pixel break up into dashes.
    @location(1) @interpolate(perspective, centroid) normal: vec3f,
    @location(2) uv: vec2f,
}

@vertex
fn vertex(in: In, @builtin(instance_index) part: u32) -> Out {
    let at = g.parts[part] * vec4f(in.at.xyz * RANGE, 1.0);
    var out: Out;
    out.clip = g.view * at;
    out.at = at.xyz;
    out.normal = (g.parts[part] * vec4f(in.normal.xyz, 0.0)).xyz;
    out.uv = in.uv;
    return out;
}

@vertex
fn shadow_vertex(in: In, @builtin(instance_index) part: u32) -> @builtin(position) vec4f {
    return g.shadow * g.parts[part] * vec4f(in.at.xyz * RANGE, 1.0);
}

fn direction_uv(d: vec3f) -> vec2f {
    return vec2f(atan2(d.z, d.x) / (2.0 * PI) + 0.5, acos(clamp(d.y, -1.0, 1.0)) / PI);
}

/// Turns the studio so its lamps catch the deck from behind.
fn studio(d: vec3f) -> vec2f {
    let c = cos(g.key.w);
    let s = sin(g.key.w);
    return direction_uv(vec3f(c * d.x - s * d.z, d.y, s * d.x + c * d.z));
}

fn reflection(d: vec3f, rough: f32) -> vec3f {
    return textureSampleLevel(env, smooth_sampler, studio(d), rough * ENV_LEVELS).rgb * ENV_LIGHT;
}

/// How much of the studio a surface sends back, by Karis's approximation.
fn env_brdf(f0: vec3f, f90: f32, rough: f32, nv: f32) -> vec3f {
    let r = rough * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y;
    let ab = vec2f(-1.04, 1.04) * a + r.zw;
    return f0 * ab.x + f90 * ab.y;
}

fn highlight(n: vec3f, v: vec3f, l: vec3f, f0: vec3f, f90: f32, rough: f32) -> vec3f {
    let h = normalize(l + v);
    let a = rough * rough;
    let a2 = a * a;
    let nl = max(dot(n, l), 0.0);
    let nv = max(dot(n, v), 1e-4);
    let nh = max(dot(n, h), 0.0);
    let gv = nl * sqrt(a2 + (1.0 - a2) * nv * nv);
    let gl = nv * sqrt(a2 + (1.0 - a2) * nl * nl);
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let f = f0 + (f90 - f0) * pow(1.0 - max(dot(v, h), 0.0), 5.0);
    return f * (0.5 / max(gv + gl, 1e-6)) * (a2 / (PI * d * d));
}

struct Lamp {
    towards: vec3f,
    light: vec3f,
}

fn lamp(at: vec3f, from_: vec3f, color: vec3f, reach: f32, angle: f32, soft: f32) -> Lamp {
    let to = from_ - at;
    let far = length(to);
    let l = to / far;
    let edge = pow(clamp(1.0 - pow(far / reach, 4.0), 0.0, 1.0), 2.0);
    let cone = smoothstep(cos(angle), cos(angle * (1.0 - soft)), dot(l, normalize(from_ - AIM)));
    return Lamp(l, color * cone * edge / max(pow(far, 1.6), 0.01));
}

fn shade(at: vec3f, n: vec3f, clip: vec4f) -> f32 {
    let p = g.shadow * vec4f(at + n * 0.0015, 1.0);
    let q = p.xyz / p.w;
    let uv = q.xy * vec2f(0.5, -0.5) + 0.5;
    // A spiral of samples, turned differently at each pixel, blurs the edge like a big soft lamp.
    let turn = fract(52.9829189 * fract(dot(clip.xy, vec2f(0.06711056, 0.00583715)))) * 2.0 * PI;
    var lit = 0.0;
    for (var i = 0u; i < 24u; i++) {
        let r = sqrt((f32(i) + 0.5) / 24.0) * 0.0042;
        let a = f32(i) * 2.3999632 + turn;
        lit += textureSampleCompareLevel(shadow_map, shadow_sampler, uv + r * vec2f(cos(a), sin(a)), q.z - 0.0006);
    }
    return lit / 24.0;
}

/// A record's grooves are circles, so each light shines back as a streak from the centre outwards
/// that stays still while the record turns. A normal map is far too coarse for that; work it out.
fn streak(at: vec3f, along: vec3f, eye: vec3f, light: vec3f, sharp: f32) -> f32 {
    let t = dot(along, normalize(normalize(light - at) + eye));
    return pow(max(0.0, 1.0 - t * t), sharp);
}

fn grooves(at: vec3f, eye: vec3f) -> vec3f {
    let r = at.xz - SPINDLE;
    let along = normalize(vec3f(-r.y, 0.0, r.x));
    let radius = length(r);
    // Bands finer than a couple of pixels would only shimmer, so fade them out.
    let px = fwidth(radius);
    // Loud and quiet passages reflect a little differently.
    let cut = 0.86 + 0.09 * sin(radius * 900.0) * (1.0 - smoothstep(0.0012, 0.0035, px))
        + 0.08 * sin(radius * 2900.0 + 1.0) * (1.0 - smoothstep(0.0004, 0.0011, px));
    let side = vec3f(1.1, 0.5, 0.15);
    let warm = 0.20 * streak(at, along, eye, g.key.xyz, 260.0) + 0.07 * streak(at, along, eye, g.key.xyz, 24.0);
    let tinted = 0.16 * streak(at, along, eye, side, 160.0) + 0.05 * streak(at, along, eye, side, 18.0);
    return cut * (vec3f(1.0, 0.95, 0.88) * warm + mix(vec3f(1.0), g.accent.rgb, 0.7) * tinted);
}

/// A CD's tracks split light into its colours, along a line through the middle for each lamp.
fn rainbow(at: vec3f, eye: vec3f, light: vec3f) -> vec3f {
    let r = normalize(vec3f(at.x, 0.0, at.z + 0.007));
    let along = vec3f(-r.z, 0.0, r.x);
    let h = normalize(light - at) + eye;
    let t = dot(along, h);
    let order = abs(dot(r, h)) * 2.6;
    let hue = 0.5 + 0.5 * cos(2.0 * PI * (order + vec3f(0.0, 0.33, 0.67)));
    return hue * exp(-t * t * 14.0);
}

/// ACES film colours, then sRGB.
fn film(light: vec3f) -> vec3f {
    let into = mat3x3f(0.59719, 0.07600, 0.02840, 0.35458, 0.90834, 0.13383, 0.04823, 0.01566, 0.83777);
    let back = mat3x3f(1.60475, -0.10208, -0.00327, -0.53108, 1.10813, -0.07276, -0.07367, -0.00605, 1.07602);
    let c = into * (light * 1.05 / 0.6);
    let fit = (c * (c + 0.0245786) - 0.000090537) / (c * (0.983729 * c + 0.4329510) + 0.238081);
    let v = clamp(back * fit, vec3f(0.0), vec3f(1.0));
    return select(1.055 * pow(v, vec3f(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3f(0.0031308));
}

@fragment
fn fragment(in: Out, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let dx = dpdx(in.at);
    let dy = dpdy(in.at);
    var uv = in.uv;
    var alpha = 1.0;
    if m.kind == 2u {
        uv = in.at.xz * 4.0 / 3.0;
        alpha = 1.0 - smoothstep(0.3, 1.02, length(in.at.xz * vec2f(1.0, 1.15)));
    }
    let eye = normalize(g.eye.xyz - in.at);
    let flat_n = normalize(in.normal) * select(-1.0, 1.0, front);

    // The texture's own directions on this surface, from how it changes between pixels.
    let ux = dpdx(uv);
    let uy = dpdy(uv);
    let across = cross(flat_n, dy);
    let down = cross(dx, flat_n);
    let t = across * ux.x + down * uy.x;
    let b = across * ux.y + down * uy.y;
    let size = max(dot(t, t), dot(b, b));
    let bump = (textureSample(normals, smooth_sampler, uv).xy * 2.0 - 1.0) * m.bump * vec2f(1.0, -1.0);
    let up = sqrt(max(0.0, 1.0 - min(1.0, dot(bump, bump))));
    let scale = select(0.0, inverseSqrt(max(size, 1e-20)), size > 1e-20);
    let n = normalize(t * scale * bump.x + b * scale * bump.y + flat_n * up);

    let wear = textureSample(surface, smooth_sampler, uv).rg;
    let turn = max(abs(dpdx(flat_n)), abs(dpdy(flat_n)));
    let uneven = max(max(turn.x, turn.y), turn.z);
    let rough = min(max(m.rough * wear.r, 0.0525) + uneven, 1.0);
    let metal = m.metal * wear.g;
    let skin = textureSample(paint, smooth_sampler, uv);
    let color = m.color.rgb * skin.rgb;
    let shine = grooves(in.at, eye);

    if m.kind == 3u {
        // The dark that gathers under the deck, which the lights alone don't make.
        let q = abs(in.uv);
        let edge = (tanh((0.64 - q) * 6.8) + tanh((0.64 + q) * 6.8)) * 0.5;
        return vec4f(0.0, 0.0, 0.0, 0.85 * clamp(edge.x * edge.y, 0.0, 1.0));
    }

    if m.kind == 4u {
        // Sharpened to a pixel, and smoothed by the samples in it.
        alpha = clamp((skin.a - 0.5) / max(fwidth(skin.a), 0.001) + 0.5, 0.0, 1.0);
        if alpha <= 0.0 {
            discard;
        }
    }
    if m.kind == 6u {
        let bar = u32(in.uv.x + 0.5);
        var on = g.lit.x >> (bar % 32u);
        if bar >= 7u {
            on = g.lit.y >> (bar - 7u);
        }
        if (on & 1u) == 0u {
            discard;
        }
    }

    var body = color * (1.0 - metal);
    if m.kind == 5u {
        body *= m.color.a;
        alpha = m.color.a;
    }
    let f0 = mix(vec3f(0.04 * m.specular), color, metal);
    let f90 = mix(m.specular, 1.0, metal);
    let nv = clamp(dot(n, eye), 0.0, 1.0);

    let soft = textureSampleLevel(env_soft, smooth_sampler, studio(n), 0.0).rgb * ENV_LIGHT;
    var light = body * soft + reflection(reflect(-eye, n), rough) * env_brdf(f0, f90, rough, nv);
    let coat_rough = min(max(m.coat_rough, 0.0525) + uneven, 1.0);
    let coat_nv = clamp(dot(flat_n, eye), 0.0, 1.0);
    var coat = reflection(reflect(-eye, flat_n), coat_rough) * env_brdf(vec3f(0.04), 1.0, coat_rough, coat_nv);

    var lamps = array<Lamp, 2>(
        lamp(in.at, g.key.xyz, vec3f(1.0, 0.8796, 0.7454) * 4.2, 2.6, 0.75, 1.0),
        lamp(in.at, g.rim.xyz, g.accent.rgb * 3.0, 2.5, 0.7, 0.9),
    );
    lamps[0].light *= shade(in.at, flat_n, in.clip);
    for (var i = 0; i < 2; i++) {
        let l = lamps[i];
        light += max(dot(n, l.towards), 0.0) * l.light * (body / PI + highlight(n, eye, l.towards, f0, f90, rough));
        coat += max(dot(flat_n, l.towards), 0.0) * l.light
            * highlight(flat_n, eye, l.towards, vec3f(0.04), 1.0, coat_rough);
    }
    light += m.glow.rgb;
    if m.kind == 1u {
        light += shine;
    }
    let through = 1.0 - m.coat * (0.04 + 0.96 * pow(1.0 - coat_nv, 5.0));
    light = light * through + coat * m.coat;
    light += m.rainbow * (rainbow(in.at, eye, g.key.xyz) * 0.5 + rainbow(in.at, eye, vec3f(1.1, 0.5, 0.15)) * 0.35
        + rainbow(in.at, eye, vec3f(0.2, 0.9, -1.0)) * 0.35);
    if m.kind == 4u || m.kind == 5u {
        return vec4f(film(light), alpha);
    }
    return vec4f(film(light) * alpha, alpha);
}

// Blurring the studio picture, once at startup.

struct Screen {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) level: u32,
}

@vertex
fn screen(@builtin(vertex_index) i: u32, @builtin(instance_index) level: u32) -> Screen {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(p * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), p, level);
}

@group(0) @binding(0) var sky: texture_2d<f32>;
@group(0) @binding(1) var sky_sampler: sampler;

/// rough runs from 0 to 1 for reflections; 2 gathers light from the whole half of the sky.
fn gather(n: vec3f, rough: f32) -> vec3f {
    let side = normalize(cross(select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(n.y) > 0.9), n));
    let other = cross(n, side);
    let a2 = pow(rough, 4.0);
    let texel = 4.0 * PI / (1024.0 * 512.0);
    var sum = vec3f(0.0);
    var weight = 0.0;
    for (var i = 0u; i < 512u; i++) {
        let u = (f32(i) + 0.5) / 512.0;
        let angle = f32(i) * 2.3999632;
        let round = side * cos(angle) + other * sin(angle);
        var l = n;
        var chance = 0.0;
        if rough > 1.5 {
            l = normalize(round * sqrt(u) + n * sqrt(1.0 - u));
            chance = sqrt(1.0 - u) / PI;
        } else {
            let z2 = (1.0 - u) / (1.0 + (a2 - 1.0) * u);
            l = reflect(-n, normalize(round * sqrt(1.0 - z2) + n * sqrt(z2)));
            let d = z2 * (a2 - 1.0) + 1.0;
            chance = a2 / (PI * d * d) / 4.0;
        }
        let nl = dot(n, l);
        if nl > 0.0 {
            let w = select(nl, 1.0, rough > 1.5);
            let lod = max(0.0, 0.5 * log2(1.0 / (512.0 * max(chance, 1e-6)) / texel) + 1.0);
            sum += textureSampleLevel(sky, sky_sampler, direction_uv(l), lod).rgb * w;
            weight += w;
        }
    }
    return sum / max(weight, 1e-4);
}

@fragment
fn blur(in: Screen) -> @location(0) vec4f {
    let a = (in.uv.x - 0.5) * 2.0 * PI;
    let p = in.uv.y * PI;
    let d = vec3f(sin(p) * cos(a), cos(p), sin(p) * sin(a));
    if in.level == 0u {
        return textureSampleLevel(sky, sky_sampler, in.uv, 1.0);
    }
    return vec4f(gather(d, f32(in.level) / ENV_LEVELS), 1.0);
}
