//! The turntable, drawn in 3D.

use bytemuck::{Pod, Zeroable, bytes_of, cast_slice};
use eframe::egui_wgpu::{RenderState, wgpu};
use egui::{Color32, TextureId};
use glam::{Mat4, Quat, Vec3, vec3};
use half::f16;
use image::RgbaImage;
use std::f32::consts::PI;
use wgpu::util::DeviceExt;

// Where things are on the model, in metres. Y is up and the front faces +Z.
const SPINDLE: Vec3 = vec3(-0.0454, 0.1035, -0.0005);
const PIVOT: Vec3 = vec3(0.1513, 0.119, -0.0846);
const STYLUS: Vec3 = vec3(0.112, 0.107, 0.142);
const LEAD_IN: f32 = 0.146; // radius of the first groove
const RUN_OUT: f32 = 0.062; // and of the last
const LABEL: f32 = 0.0502;
const TURN: f32 = 100.0 / 3.0 / 60.0 * 2.0 * PI; // 33⅓ rpm
/// How far the arm lifts to travel.
const UP: f32 = -0.035;
/// Metres either side of the middle, as packed by tools/bake-deck.mjs.
const RANGE: f32 = 0.4;

const SHADOW: u32 = 2048;
const SAMPLES: u32 = 4;
const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
const HDR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
const RECORD: u32 = 3;
const TABLE: u32 = 4;

fn flat_distance(a: Vec3, b: Vec3) -> f32 {
    (a.x - b.x).hypot(a.z - b.z)
}

/// The arm's angle at the pivot when the stylus is this far from the spindle.
fn swing(radius: f32) -> f32 {
    let (reach, span) = (flat_distance(STYLUS, PIVOT), flat_distance(SPINDLE, PIVOT));
    ((reach * reach + span * span - radius * radius) / (2.0 * reach * span)).acos()
}

/// Arm rotation that puts the stylus on the groove, from 0 (lead-in) to 1 (by the label).
fn arm_angle(progress: f32) -> f32 {
    swing(LEAD_IN + (RUN_OUT - LEAD_IN) * progress) - swing(flat_distance(STYLUS, SPINDLE))
}

fn ease(from: f32, to: f32, dt: f32, seconds: f32) -> f32 {
    to + (from - to) * (-dt / seconds).exp()
}

fn smooth(x: f32, from: f32, to: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Default, PartialEq)]
pub struct Look {
    /// Changes when a different record goes on; None for an empty platter.
    pub key: Option<String>,
    pub spinning: bool,
    /// Where one track ends and the next begins, as progress through the side.
    pub gaps: Vec<f32>,
    pub accent: Color32,
}

/// Everything that moves.
#[derive(Default)]
struct Motion {
    look: Look,
    shown: Option<String>,
    /// Seconds into changing the record.
    change: Option<f32>,
    /// The record on the platter needs its label and gaps drawn again.
    undressed: bool,
    turn: f32,
    speed: f32,
    yaw: f32,
    tip: f32,
    view: [f32; 2],
    want: [f32; 2],
    awake: f32,
}

impl Motion {
    fn set(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        if look.key != self.shown && (self.change.is_none() || look.key != self.look.key) {
            // Skip taking the old record off when there is none.
            self.change = Some(if self.shown.is_none() && self.yaw > -0.05 { 1.5 } else { 0.0 });
        } else if look.key == self.shown {
            self.undressed = true;
        }
        self.look = look;
        self.awake = 2.5;
    }

    fn moving(&self) -> bool {
        self.awake > 0.0 || self.look.spinning || self.speed > 0.001 || self.change.is_some()
    }

    /// Moves everything along, and says where each part goes and whether shadows changed.
    fn step(&mut self, dt: f32, progress: f32) -> ([Mat4; 5], bool) {
        self.awake -= dt;
        // Changing the record: arm away, old one off, new one on, arm back.
        let (mut height, mut away) = (0.0, false);
        if let Some(t) = self.change.as_mut() {
            *t += dt;
            let t = *t;
            away = t < 2.5;
            if t >= 1.5 && self.shown != self.look.key {
                self.shown = self.look.key.clone();
                self.undressed = true;
            }
            height = if t < 1.5 { smooth(t, 0.7, 1.5) } else { 1.0 - smooth(t, 1.5, 2.4) };
            if t > 2.6 {
                self.change = None;
            }
            self.awake = 2.5;
        }
        let playing = self.look.spinning && !away && self.look.key.is_some();
        let speed = if self.look.spinning && !(away && height > 0.0) { TURN } else { 0.0 };
        self.speed = ease(self.speed, speed, dt, 0.45);
        self.turn = (self.turn - self.speed * dt) % (2.0 * PI);

        // Up, across, then down.
        let target = if playing { arm_angle(progress) } else { 0.0 };
        let there = (self.yaw - target).abs() < 0.012;
        let before = self.yaw + self.tip;
        if there || self.tip < UP * 0.6 {
            self.yaw = ease(self.yaw, target, dt, if there { 0.6 } else { 0.38 });
        }
        let down = (STYLUS.y - SPINDLE.y).atan2(flat_distance(STYLUS, PIVOT));
        let tip = match (there, playing) {
            (false, _) => UP,
            (true, true) => down,
            (true, false) => 0.0,
        };
        self.tip = ease(self.tip, tip, dt, if there { 0.22 } else { 0.1 });
        let moved = (self.yaw + self.tip - before).abs() > 1e-6 || self.change.is_some();
        // No record is perfectly flat: the arm rides up and down once a turn.
        let warp = if playing && there { self.turn.sin() * 0.0007 } else { 0.0 };
        for (view, want) in self.view.iter_mut().zip(self.want) {
            *view = ease(*view, want, dt, 0.35);
        }

        let middle = vec3(SPINDLE.x, 0.0, SPINDLE.z);
        let platter = Mat4::from_translation(middle) * Mat4::from_rotation_y(self.turn);
        // Up off the spindle first, then out past the left edge, whichever way the platter stopped.
        let out = smooth(height, 0.12, 1.0) * 1.05;
        let lift = vec3(-out * self.turn.cos(), smooth(height, 0.0, 0.3) * 0.05, -out * self.turn.sin());
        let arm = STYLUS - PIVOT;
        let tip_axis = vec3(arm.z, 0.0, -arm.x).normalize();
        let parts = [
            Mat4::IDENTITY,
            platter * Mat4::from_translation(-middle),
            Mat4::from_translation(PIVOT)
                * Mat4::from_rotation_y(self.yaw)
                * Mat4::from_quat(Quat::from_axis_angle(tip_axis, self.tip + warp))
                * Mat4::from_translation(-PIVOT),
            platter * Mat4::from_translation(lift - middle),
            Mat4::from_scale(Vec3::splat(1.5 / RANGE)),
        ];
        (parts, moved)
    }

    fn record_visible(&self) -> bool {
        self.shown.is_some() && !self.change.is_some_and(|t| (1.45..1.5).contains(&t))
    }

    fn camera(&self, [width, height]: [f32; 2], inset: f32) -> (Mat4, Vec3) {
        let open = (width - inset).max(200.0);
        // Far enough back that the whole deck fits the space beside the text.
        let far = 0.98 * (1.36 / (open / height)).max(1.0);
        let around = 0.16 + self.view[0] * 0.75;
        let above = 0.86 - self.view[1] * 0.42;
        let eye =
            vec3(around.sin() * above.cos() * far, 0.07 + above.sin() * far, around.cos() * above.cos() * far);
        let view = Mat4::look_at_rh(eye, vec3(0.0, 0.065, 0.01), Vec3::Y);
        let lens = Mat4::perspective_rh(27f32.to_radians(), width / height, 0.1, 5.0);
        (Mat4::from_translation(vec3(-inset / width, 0.0, 0.0)) * lens * view, eye)
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Globals {
    view: Mat4,
    shadow: Mat4,
    eye: [f32; 4],
    accent: [f32; 4],
    parts: [Mat4; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Material {
    color: [f32; 4],
    glow: [f32; 4],
    metal: f32,
    rough: f32,
    bump: f32,
    kind: u32,
    coat: f32,
    coat_rough: f32,
    specular: f32,
    pad: f32,
}

const PLAIN: Material = Material {
    color: [1.0; 4],
    glow: [0.0; 4],
    metal: 0.0,
    rough: 1.0,
    bump: 0.0,
    kind: 0,
    coat: 0.0,
    coat_rough: 0.0,
    specular: 1.0,
    pad: 0.0,
};

const fn grey(v: f32) -> [f32; 4] {
    [v, v, v, 1.0]
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Vertex {
    at: [i16; 4],
    normal: [i8; 4],
    uv: [f16; 2],
}

fn point(at: Vec3, uv: [f32; 2]) -> Vertex {
    let at = (at / RANGE * 32767.0).to_array().map(|v| v.round() as i16);
    Vertex { at: [at[0], at[1], at[2], 0], normal: [0, 127, 0, 0], uv: uv.map(f16::from_f32) }
}

struct Mesh {
    part: u32,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    count: u32,
}

struct Thing {
    mesh: Mesh,
    material: wgpu::BindGroup,
    uniform: wgpu::Buffer,
}

struct Target {
    size: [u32; 2],
    color: wgpu::TextureView,
    many: wgpu::TextureView,
    depth: wgpu::TextureView,
}

pub struct Stage {
    gpu: RenderState,
    material_layout: wgpu::BindGroupLayout,
    solid: wgpu::RenderPipeline,
    clear: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    shadow_group: wgpu::BindGroup,
    scene_group: wgpu::BindGroup,
    shadow_map: wgpu::TextureView,
    /// A flat normal, an even surface and white paint.
    blank: [wgpu::TextureView; 3],
    things: Vec<Thing>,
    /// The table, then the contact shadow on it.
    ground: [Thing; 2],
    lamps: Vec<usize>,
    label: Thing,
    label_art: Option<RgbaImage>,
    gaps: Option<Thing>,
    target: Option<Target>,
    texture: Option<TextureId>,
    motion: Motion,
    drawn: bool,
}

fn view_of(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&Default::default())
}

fn halve(px: &[u8], w: usize, h: usize, n: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(px.len() / 4);
    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            for c in 0..n {
                let at = |x: usize, y: usize| u32::from(px[(y.min(h - 1) * w + x.min(w - 1)) * n + c]);
                out.push(((at(x, y) + at(x + 1, y) + at(x, y + 1) + at(x + 1, y + 1) + 2) / 4) as u8);
            }
        }
    }
    out
}

/// Uploads a picture whose sides are powers of two, with every smaller size of it. `keep` picks channels.
fn upload(gpu: &RenderState, image: &RgbaImage, keep: &[usize], format: wgpu::TextureFormat) -> wgpu::TextureView {
    let (mut w, mut h) = (image.width() as usize, image.height() as usize);
    let mut px: Vec<u8> = image.pixels().flat_map(|p| keep.iter().map(|c| p.0[*c])).collect();
    let mip_level_count = w.max(h).ilog2() + 1;
    let mut all = px.clone();
    for _ in 1..mip_level_count {
        px = halve(&px, w, h, keep.len());
        (w, h) = (w.div_ceil(2), h.div_ceil(2));
        all.extend_from_slice(&px);
    }
    let descriptor = wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: image.width(), height: image.height(), depth_or_array_layers: 1 },
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    view_of(&gpu.device.create_texture_with_data(&gpu.queue, &descriptor, Default::default(), &all))
}

fn picture(bytes: &[u8]) -> image::ImageResult<RgbaImage> {
    Ok(image::load_from_memory(bytes)?.into_rgba8())
}

fn canvas(gpu: &RenderState, size: [u32; 2], levels: u32, samples: u32, format: wgpu::TextureFormat) -> wgpu::Texture {
    let read = if samples == 1 { wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC } else { wgpu::TextureUsages::empty() };
    gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        mip_level_count: levels,
        sample_count: samples,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | read,
        view_formats: &[],
    })
}

type Onto<'a> = (&'a wgpu::TextureView, Option<&'a wgpu::TextureView>);

fn pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder, color: Option<Onto>, depth: Option<&wgpu::TextureView>,
) -> wgpu::RenderPass<'a> {
    let colors = color.map(|(view, resolve_target)| {
        let store = if resolve_target.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store };
        let ops = wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store };
        [Some(wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target, ops })]
    });
    let store = if color.is_some() { wgpu::StoreOp::Discard } else { wgpu::StoreOp::Store };
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: colors.as_ref().map_or(&[], |c| c.as_slice()),
        depth_stencil_attachment: depth.map(|view| wgpu::RenderPassDepthStencilAttachment {
            view,
            depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store }),
            stencil_ops: None,
        }),
        ..Default::default()
    })
}

struct Kind<'a> {
    vertex: &'a str,
    fragment: Option<(&'a str, wgpu::TextureFormat)>,
    depth: bool,
    blend: bool,
    samples: u32,
}

fn pipeline(
    gpu: &RenderState, shader: &wgpu::ShaderModule, layouts: &[&wgpu::BindGroupLayout], kind: Kind,
) -> wgpu::RenderPipeline {
    let layouts: Vec<_> = layouts.iter().map(|l| Some(*l)).collect();
    let layout = gpu.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: None,
        bind_group_layouts: &layouts,
        immediate_size: 0,
    });
    let attributes = wgpu::vertex_attr_array![0 => Snorm16x4, 1 => Snorm8x4, 2 => Float16x2];
    let vertices = [Some(wgpu::VertexBufferLayout {
        array_stride: size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attributes,
    })];
    let targets = [kind.fragment.map(|(_, format)| wgpu::ColorTargetState {
        format,
        blend: kind.blend.then_some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        write_mask: wgpu::ColorWrites::ALL,
    })];
    gpu.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(kind.vertex),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some(kind.vertex),
            compilation_options: Default::default(),
            buffers: if kind.depth { &vertices } else { &[] },
        },
        primitive: Default::default(),
        depth_stencil: kind.depth.then(|| wgpu::DepthStencilState {
            format: DEPTH,
            depth_write_enabled: Some(!kind.blend),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState { count: kind.samples, ..Default::default() },
        fragment: kind.fragment.map(|(entry, _)| wgpu::FragmentState {
            module: shader,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

const FILTERED: wgpu::BindingType = wgpu::BindingType::Texture {
    sample_type: wgpu::TextureSampleType::Float { filterable: true },
    view_dimension: wgpu::TextureViewDimension::D2,
    multisampled: false,
};
const UNIFORM: wgpu::BindingType = wgpu::BindingType::Buffer {
    ty: wgpu::BufferBindingType::Uniform,
    has_dynamic_offset: false,
    min_binding_size: None,
};
const SAMPLER: wgpu::BindingType = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering);

fn layout(gpu: &RenderState, kinds: &[wgpu::BindingType]) -> wgpu::BindGroupLayout {
    let entries: Vec<_> = (0..)
        .zip(kinds)
        .map(|(binding, ty)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: *ty,
            count: None,
        })
        .collect();
    gpu.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: None, entries: &entries })
}

fn group(gpu: &RenderState, layout: &wgpu::BindGroupLayout, all: &[wgpu::BindingResource]) -> wgpu::BindGroup {
    let entries: Vec<_> =
        (0..).zip(all).map(|(binding, r)| wgpu::BindGroupEntry { binding, resource: r.clone() }).collect();
    gpu.device.create_bind_group(&wgpu::BindGroupDescriptor { label: None, layout, entries: &entries })
}

/// The studio's light: sharp to blurred reflections, and the glow from all around.
fn studio(gpu: &RenderState, shader: &wgpu::ShaderModule) -> image::ImageResult<[wgpu::TextureView; 2]> {
    const LEVELS: u32 = 8;
    let picture = image::load_from_memory(include_bytes!("../../assets/studio.hdr"))?.into_rgb32f();
    let (mut w, mut h) = (picture.width() as usize, picture.height() as usize);
    let size = wgpu::Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 };
    let mut level: Vec<[f32; 3]> = picture.pixels().map(|p| p.0).collect();
    let mut data: Vec<f16> = vec![];
    for i in 0..LEVELS {
        if i > 0 {
            // The image crate would cut off everything brighter than white, and that's the lamps.
            let at = |x: usize, y: usize, c: usize| level[y * w + x][c];
            let four = |x, y, c| (at(x, y, c) + at(x + 1, y, c) + at(x, y + 1, c) + at(x + 1, y + 1, c)) / 4.0;
            let half = (0..h / 2).flat_map(|y| (0..w / 2).map(move |x| [0, 1, 2].map(|c| four(x * 2, y * 2, c))));
            level = half.collect();
            (w, h) = (w / 2, h / 2);
        }
        data.extend(level.iter().flat_map(|p| [p[0], p[1], p[2], 1.0]).map(f16::from_f32));
    }
    let descriptor = wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: LEVELS,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: HDR,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    let sky = gpu.device.create_texture_with_data(&gpu.queue, &descriptor, Default::default(), cast_slice(&data));
    let inputs = layout(gpu, &[FILTERED, SAMPLER]);
    let kind =
        Kind { vertex: "screen", fragment: Some(("blur", HDR)), depth: false, blend: false, samples: 1 };
    let blur = pipeline(gpu, shader, &[&inputs], kind);
    let bound = group(
        gpu,
        &inputs,
        &[wgpu::BindingResource::TextureView(&view_of(&sky)), wgpu::BindingResource::Sampler(&sampler(gpu, 1))],
    );
    let sharp = canvas(gpu, [512, 256], 6, 1, HDR);
    let soft = canvas(gpu, [64, 32], 1, 1, HDR);
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let mut draw = |view: &wgpu::TextureView, level: u32| {
        let mut p = pass(&mut encoder, Some((view, None)), None);
        p.set_pipeline(&blur);
        p.set_bind_group(0, &bound, &[]);
        p.draw(0..3, level..level + 1);
    };
    for level in 0..6 {
        let one = wgpu::TextureViewDescriptor { base_mip_level: level, mip_level_count: Some(1), ..Default::default() };
        draw(&sharp.create_view(&one), level);
    }
    draw(&view_of(&soft), 10); // twice as rough as anything: light from everywhere
    gpu.queue.submit([encoder.finish()]);
    Ok([view_of(&sharp), view_of(&soft)])
}

fn sampler(gpu: &RenderState, anisotropy_clamp: u16) -> wgpu::Sampler {
    gpu.device.create_sampler(&wgpu::SamplerDescriptor {
        address_mode_u: wgpu::AddressMode::Repeat,
        address_mode_v: wgpu::AddressMode::Repeat,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        anisotropy_clamp,
        ..Default::default()
    })
}

fn mesh(gpu: &RenderState, part: u32, vertices: &[u8], indices: &[u8]) -> Mesh {
    let buffer = |contents, usage| {
        gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: None, contents, usage })
    };
    Mesh {
        part,
        vertices: buffer(vertices, wgpu::BufferUsages::VERTEX),
        indices: buffer(indices, wgpu::BufferUsages::INDEX),
        count: (indices.len() / 4) as u32,
    }
}

fn quad(gpu: &RenderState, part: u32, x: f32, z: f32, y: f32) -> Mesh {
    let corner = |u: f32, v: f32| point(vec3(u * x, y, v * z), [u, v]);
    let corners = [corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0)];
    mesh(gpu, part, cast_slice(&corners), cast_slice(&[0u32, 1, 2, 0, 2, 3]))
}

/// Rings around the spindle, just above the record. A ring from zero is a disc.
fn rings(gpu: &RenderState, rings: &[[f32; 2]], lift: f32) -> Mesh {
    const STEPS: u32 = 128;
    let (mut vertices, mut indices) = (vec![], vec![]);
    for [inner, outer] in rings {
        let first = vertices.len() as u32;
        for i in 0..=STEPS {
            let (z, x) = (i as f32 / STEPS as f32 * 2.0 * PI).sin_cos();
            for r in [*inner, *outer] {
                let uv = [x, z].map(|v| 0.5 + v * r / outer * 0.5);
                vertices.push(point(SPINDLE + vec3(x * r, lift, z * r), uv));
            }
            if i < STEPS {
                let a = first + i * 2;
                indices.extend([a, a + 3, a + 1, a, a + 2, a + 3]);
            }
        }
    }
    mesh(gpu, RECORD, cast_slice(&vertices), cast_slice(&indices))
}

fn linear(c: Color32) -> [f32; 4] {
    egui::Rgba::from(c).to_array()
}

fn thing(
    gpu: &RenderState, layout: &wgpu::BindGroupLayout, mesh: Mesh, material: Material, maps: [&wgpu::TextureView; 3],
) -> Thing {
    let uniform = gpu.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: bytes_of(&material),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let [a, b, c] = maps.map(wgpu::BindingResource::TextureView);
    let material = group(gpu, layout, &[uniform.as_entire_binding(), a, b, c]);
    Thing { mesh, material, uniform }
}

impl Stage {
    /// Slow enough to do away from the window's thread.
    pub fn load(gpu: RenderState) -> anyhow::Result<Self> {
        let shader = gpu.device.create_shader_module(wgpu::include_wgsl!("stage.wgsl"));
        let shadow_layout = layout(&gpu, &[UNIFORM]);
        let depth = wgpu::BindingType::Texture {
            sample_type: wgpu::TextureSampleType::Depth,
            view_dimension: wgpu::TextureViewDimension::D2,
            multisampled: false,
        };
        let compared = wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Comparison);
        let scene_layout = layout(&gpu, &[UNIFORM, FILTERED, FILTERED, SAMPLER, depth, compared]);
        let material_layout = layout(&gpu, &[UNIFORM, FILTERED, FILTERED, FILTERED]);
        let scene = [&scene_layout, &material_layout];
        let drawn = |blend| Kind {
            vertex: "vertex",
            fragment: Some(("fragment", COLOR)),
            depth: true,
            blend,
            samples: SAMPLES,
        };
        let solid = pipeline(&gpu, &shader, &scene, drawn(false));
        let clear = pipeline(&gpu, &shader, &scene, drawn(true));
        let dark = Kind { vertex: "shadow_vertex", fragment: None, depth: true, blend: false, samples: 1 };
        let shadow = pipeline(&gpu, &shader, &[&shadow_layout], dark);

        let [sharp, soft] = studio(&gpu, &shader)?;
        let globals = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let shadow_map = view_of(&canvas(&gpu, [SHADOW; 2], 1, 1, DEPTH));
        let compare = gpu.device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            compare: Some(wgpu::CompareFunction::LessEqual),
            ..Default::default()
        });
        let shadow_group = group(&gpu, &shadow_layout, &[globals.as_entire_binding()]);
        let scene_group = group(
            &gpu,
            &scene_layout,
            &[
                globals.as_entire_binding(),
                wgpu::BindingResource::TextureView(&sharp),
                wgpu::BindingResource::TextureView(&soft),
                wgpu::BindingResource::Sampler(&sampler(&gpu, 16)),
                wgpu::BindingResource::TextureView(&shadow_map),
                wgpu::BindingResource::Sampler(&compare),
            ],
        );

        let (two, four) = (wgpu::TextureFormat::Rg8Unorm, wgpu::TextureFormat::Rgba8UnormSrgb);
        let bumps = |bytes| picture(bytes).map(|i| upload(&gpu, &i, &[0, 1], two));
        // Roughness is in green and metal in blue.
        let wear = |bytes| picture(bytes).map(|i| upload(&gpu, &i, &[1, 2], two));
        let dot = |px| RgbaImage::from_pixel(1, 1, image::Rgba(px));
        let level = upload(&gpu, &dot([128, 128, 255, 255]), &[0, 1], two);
        let even = upload(&gpu, &dot([255; 4]), &[0, 1], two);
        let white = upload(&gpu, &dot([255; 4]), &[0, 1, 2, 3], four);
        let brushed = bumps(include_bytes!("../../assets/brushed_normal.webp"))?;
        let plastic = bumps(include_bytes!("../../assets/plastic_normal.webp"))?;
        let vinyl = bumps(include_bytes!("../../assets/record_normal.webp"))?;
        let chrome_wear = wear(include_bytes!("../../assets/chrome_rough.webp"))?;
        let plate_wear = wear(include_bytes!("../../assets/plate_rough.webp"))?;
        let plastic_wear = wear(include_bytes!("../../assets/plastic_rough.webp"))?;
        let rubber_wear = wear(include_bytes!("../../assets/rubber_rough.webp"))?;

        let deck: &[u8] = include_bytes!("../../assets/deck.bin");
        let word = |at: usize| u32::from_le_bytes([deck[at], deck[at + 1], deck[at + 2], deck[at + 3]]);
        let (mut things, mut lamps, mut at) = (vec![], vec![], 4);
        for _ in 0..word(0) {
            let [part, kind, vertices, indices] = [0, 4, 8, 12].map(|o| word(at + o));
            let split = at + 16 + vertices as usize * size_of::<Vertex>();
            let end = split + indices as usize * 4;
            let mesh = mesh(&gpu, part, &deck[at + 16..split], &deck[split..end]);
            at = end;
            let cable = |r, g, b| Material { color: [r, g, b, 1.0], rough: 0.806, ..PLAIN };
            let black = Material { color: grey(0.0097), ..PLAIN };
            // In the order of the model's materials.
            let (material, maps) = match kind {
                0 => (
                    Material { metal: 0.9, bump: 1.0, coat: 0.3, coat_rough: 0.15, specular: 0.0, ..black },
                    [&brushed, &chrome_wear, &white],
                ),
                // The model is gold all over: graphite for the plate, steel for everything that moves.
                1 => {
                    let (color, metal, rough) = if part == 0 { (0x4b4e54, 0.61, 0.27) } else { (0xc9ccd2, 1.0, 0.24) };
                    let [_, r, g, b] = u32::to_be_bytes(color);
                    let color = linear(Color32::from_rgb(r, g, b));
                    let steel = Material { color, metal, rough, coat: 0.25, coat_rough: 0.04, ..PLAIN };
                    // The wear looks like smudges on something as big and flat as the plate.
                    (steel, [&level, if part == 0 { &even } else { &plate_wear }, &white])
                }
                2 => (cable(0.087, 0.214, 0.8), [&level, &even, &white]),
                3 => (cable(0.075, 0.8, 0.123), [&level, &even, &white]),
                4 => (
                    Material { metal: 0.05, bump: 0.15, coat: 1.0, coat_rough: 0.04, ..black },
                    [&plastic, &plastic_wear, &white],
                ),
                5 => (cable(0.8, 0.085, 0.083), [&level, &even, &white]),
                6 => (cable(0.744, 0.744, 0.744), [&level, &even, &white]),
                7 => {
                    lamps.push(things.len());
                    (PLAIN, [&level, &even, &white])
                }
                8 => (
                    Material { color: grey(0.604), metal: 1.0, specular: 0.0, ..PLAIN },
                    [&level, &chrome_wear, &white],
                ),
                9 => (
                    Material { color: grey(0.0034), bump: 1.0, specular: 0.5, ..PLAIN },
                    [&plastic, &rubber_wear, &white],
                ),
                _ => {
                    let color = linear(Color32::from_rgb(0x1c, 0x1c, 0x20));
                    let grooved = Material { color, metal: 1.0, rough: 0.38, bump: 0.4, kind: 1, ..PLAIN };
                    (grooved, [&vinyl, &even, &white])
                }
            };
            things.push(thing(&gpu, &material_layout, mesh, material, maps));
        }

        let wood = upload(&gpu, &picture(include_bytes!("../../assets/walnut_diff.webp"))?, &[0, 1, 2, 3], four);
        let grain = bumps(include_bytes!("../../assets/walnut_nor_gl.webp"))?;
        let wood_wear = wear(include_bytes!("../../assets/walnut_rough.webp"))?;
        let table = Material {
            color: linear(Color32::from_rgb(0x6f, 0x5a, 0x49)),
            rough: 0.75,
            bump: 1.0,
            coat: 0.25,
            coat_rough: 0.35,
            kind: 2,
            ..PLAIN
        };
        let gathered = Material { kind: 3, ..PLAIN };
        let under = quad(&gpu, 0, 0.452 / 1.2, 0.351 / 1.2, 0.0006);
        let ground = [
            thing(&gpu, &material_layout, quad(&gpu, TABLE, RANGE, RANGE, 0.0), table, [&grain, &wood_wear, &wood]),
            thing(&gpu, &material_layout, under, gathered, [&level, &even, &white]),
        ];
        let disc = rings(&gpu, &[[0.0, LABEL]], 0.0004);
        let label = thing(&gpu, &material_layout, disc, PLAIN, [&level, &even, &white]);
        Ok(Self {
            material_layout,
            solid,
            clear,
            shadow,
            globals,
            shadow_group,
            scene_group,
            shadow_map,
            blank: [level, even, white],
            things,
            ground,
            lamps,
            label,
            label_art: None,
            gaps: None,
            target: None,
            texture: None,
            motion: Motion { awake: 2.5, ..Default::default() },
            drawn: false,
            gpu,
        })
    }

    pub fn set(&mut self, look: Look) {
        self.motion.set(look);
    }

    /// The picture for the paper label.
    pub fn set_label(&mut self, art: Option<RgbaImage>) {
        self.label_art = art;
        self.motion.undressed = true;
        self.motion.awake = 2.5;
    }

    /// Look around, from -1 to 1 each way.
    pub fn turn(&mut self, want: [f32; 2]) {
        if want != self.motion.want {
            self.motion.want = want;
            self.motion.awake = 2.5;
        }
    }

    pub fn moving(&self) -> bool {
        self.motion.moving()
    }

    /// Puts the current record's label and gaps on it.
    fn dress(&mut self) {
        let [level, even, white] = &self.blank;
        let color = if self.label_art.is_some() { [1.0; 4] } else { linear(self.motion.look.accent) };
        let four = wgpu::TextureFormat::Rgba8UnormSrgb;
        let art = self.label_art.as_ref().map(|a| upload(&self.gpu, a, &[0, 1, 2, 3], four));
        let paper = Material { color, rough: 0.55, ..PLAIN };
        self.gpu.queue.write_buffer(&self.label.uniform, 0, bytes_of(&paper));
        let [a, b, c] = [level, even, art.as_ref().unwrap_or(white)].map(wgpu::BindingResource::TextureView);
        self.label.material =
            group(&self.gpu, &self.material_layout, &[self.label.uniform.as_entire_binding(), a, b, c]);
        let gaps: Vec<_> = (self.motion.look.gaps.iter())
            .map(|g| LEAD_IN + (RUN_OUT - LEAD_IN) * g)
            .map(|r| [r - 0.0004, r + 0.0004])
            .collect();
        self.gaps = (!gaps.is_empty()).then(|| {
            let dark = Material { color: grey(0.0009), rough: 0.7, ..PLAIN };
            thing(&self.gpu, &self.material_layout, rings(&self.gpu, &gaps, 0.00015), dark, [level, even, white])
        });
    }

    fn resize(&mut self, size: [u32; 2]) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let target = Target {
            size,
            color: view_of(&canvas(&self.gpu, size, 1, 1, COLOR)),
            many: view_of(&canvas(&self.gpu, size, 1, SAMPLES, COLOR)),
            depth: view_of(&canvas(&self.gpu, size, 1, SAMPLES, DEPTH)),
        };
        let mut renderer = self.gpu.renderer.write();
        let filter = wgpu::FilterMode::Linear;
        match self.texture {
            Some(id) => renderer.update_egui_texture_from_wgpu_texture(&self.gpu.device, &target.color, filter, id),
            None => self.texture = Some(renderer.register_native_texture(&self.gpu.device, &target.color, filter)),
        }
        drop(renderer);
        self.target = Some(target);
        self.drawn = false;
    }

    /// Draws the next moment, if anything moves. `inset` is how much of the right side the text covers.
    pub fn draw(&mut self, size: [u32; 2], inset: f32, progress: f32, dt: f32) -> Option<TextureId> {
        let size = size.map(|v| v.clamp(16, 4096));
        self.resize(size);
        if !self.motion.moving() && self.drawn {
            return self.texture;
        }
        let (parts, moved) = self.motion.step(dt, progress);
        if std::mem::take(&mut self.motion.undressed) {
            self.dress();
        }
        let shadows = moved || !self.drawn;
        self.drawn = true;
        let accent = linear(self.motion.look.accent);
        let (view, eye) = self.motion.camera(size.map(|v| v as f32), inset);
        let from = vec3(-0.55, 0.95, -0.35);
        let shadow = Mat4::perspective_rh(1.5, 1.0, 0.4, 2.0) * Mat4::look_at_rh(from, vec3(0.0, 0.08, 0.0), Vec3::Y);
        let globals = Globals { view, shadow, eye: eye.extend(1.0).to_array(), accent, parts };
        self.gpu.queue.write_buffer(&self.globals, 0, bytes_of(&globals));
        let bright = if self.motion.look.spinning { 1.6 } else { 0.35 };
        let lamp =
            Material { color: grey(0.0), glow: accent.map(|v| v * bright), rough: 0.79, specular: 0.0, ..PLAIN };
        for i in &self.lamps {
            self.gpu.queue.write_buffer(&self.things[*i].uniform, 0, bytes_of(&lamp));
        }

        let target = self.target.as_ref()?;
        let mut encoder = self.gpu.device.create_command_encoder(&Default::default());
        let draw = |p: &mut wgpu::RenderPass, mesh: &Mesh| {
            p.set_vertex_buffer(0, mesh.vertices.slice(..));
            p.set_index_buffer(mesh.indices.slice(..), wgpu::IndexFormat::Uint32);
            p.draw_indexed(0..mesh.count, 0, mesh.part..mesh.part + 1);
        };
        if shadows {
            let mut p = pass(&mut encoder, None, Some(&self.shadow_map));
            p.set_pipeline(&self.shadow);
            p.set_bind_group(0, &self.shadow_group, &[]);
            for t in self.things.iter().filter(|t| t.mesh.part != RECORD) {
                draw(&mut p, &t.mesh);
            }
        }
        let mut p = pass(&mut encoder, Some((&target.many, Some(&target.color))), Some(&target.depth));
        p.set_bind_group(0, &self.scene_group, &[]);
        p.set_pipeline(&self.solid);
        let record = self.motion.record_visible();
        for t in self.things.iter().chain([&self.label]).chain(&self.gaps) {
            if t.mesh.part != RECORD || record {
                p.set_bind_group(1, &t.material, &[]);
                draw(&mut p, &t.mesh);
            }
        }
        p.set_pipeline(&self.clear);
        for t in &self.ground {
            p.set_bind_group(1, &t.material, &[]);
            draw(&mut p, &t.mesh);
        }
        drop(p);
        self.gpu.queue.submit([encoder.finish()]);
        self.texture
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_needle_reaches_every_groove() {
        for progress in [0.0, 0.5, 1.0] {
            let turned = Mat4::from_rotation_y(arm_angle(progress)).transform_vector3(STYLUS - PIVOT) + PIVOT;
            let radius = LEAD_IN + (RUN_OUT - LEAD_IN) * progress;
            assert!((flat_distance(turned, SPINDLE) - radius).abs() < 1e-4, "at {progress}");
        }
    }

    #[test]
    fn a_new_record_goes_on_and_the_needle_follows() {
        let mut m = Motion::default();
        assert!(!m.moving());
        m.set(Look { key: Some("a".into()), spinning: true, ..Default::default() });
        for _ in 0..600 {
            m.step(0.016, 0.0);
        }
        assert!(m.record_visible() && m.change.is_none());
        assert!((m.yaw - arm_angle(0.0)).abs() < 0.012 && m.tip > 0.0, "the needle is down");
        m.set(Look::default());
        for _ in 0..900 {
            m.step(0.016, 0.0);
        }
        assert!(!m.record_visible() && !m.moving() && m.yaw.abs() < 0.012);
    }
    /// For looking at the picture on its own: STAGE_PICTURE=stage.png cargo test draws -- --ignored
    #[test]
    #[ignore = "needs a graphics card"]
    fn draws_a_picture() {
        let instance = wgpu::Instance::default();
        let adapter = futures::executor::block_on(instance.request_adapter(&Default::default())).unwrap();
        let limits = wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
        let (device, queue) = futures::executor::block_on(adapter.request_device(&limits)).unwrap();
        let renderer = eframe::egui_wgpu::Renderer::new(&device, COLOR, Default::default());
        let renderer = std::sync::Arc::new(egui::mutex::RwLock::new(renderer));
        let gpu =
            RenderState { adapter, available_adapters: vec![], instance, device, queue, target_format: COLOR, renderer };
        let mut stage = Stage::load(gpu.clone()).unwrap();
        let accent = Color32::from_rgb(0xe8, 0xb4, 0xb4);
        stage.set(Look { key: Some("a".into()), spinning: true, gaps: vec![0.3, 0.6], accent });
        let size = [1608, 1192];
        for _ in 0..400 {
            stage.draw(size, 540.0, 0.0, 0.02);
        }
        let row = (size[0] * 4).next_multiple_of(256);
        let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: u64::from(row * size[1]),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: None };
        encoder.copy_texture_to_buffer(
            stage.target.as_ref().unwrap().color.texture().as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
            wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
        );
        gpu.queue.submit([encoder.finish()]);
        buffer.slice(..).map_async(wgpu::MapMode::Read, |r| r.unwrap());
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
        let bytes = buffer.slice(..).get_mapped_range().unwrap().to_vec();
        let picture = RgbaImage::from_fn(size[0], size[1], |x, y| {
            let i = (y * row + x * 4) as usize;
            image::Rgba([bytes[i], bytes[i + 1], bytes[i + 2], 255])
        });
        assert!(picture.pixels().any(|p| p.0[0] > 200), "something is lit");
        if let Ok(path) = std::env::var("STAGE_PICTURE") {
            picture.save(path).unwrap();
        }
    }
}
