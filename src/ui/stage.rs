//! The turntable and the other players, drawn in 3D.

use crate::player::Player;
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
/// Which matrix moves what. The other players use the turntable's numbers for whatever moves alike.
const BODY: u32 = 0;
const LID: u32 = 1;
const RECORD: u32 = 3;
const TABLE: u32 = 4;
/// The tape's reels, or the boombox's speakers. A Walkman's own spindles turn with the reels.
const LEFT: u32 = 5;
const RIGHT: u32 = 6;
const SPINDLES: [u32; 2] = [2, 7];

// The other players, as laid out by tools/bake-players.mjs.
const LID_HINGE: Vec3 = vec3(0.1392, 0.0942, -0.036);
const REELS: [Vec3; 2] = [vec3(0.045, 0.09, -0.0957), vec3(0.045, 0.09, 0.0288)];
const DISC: Vec3 = vec3(0.0, 0.0455, -0.007);
const DISC_HOLE: f32 = 0.0207;
const DISC_PRINT: f32 = 0.055;
const DISC_EDGE: f32 = 0.1605;
/// The middle and half the size of the label on a tape: loose, and in the boombox.
const TAPE_LABEL: Vec3 = vec3(0.0372, 0.1121, -0.0335);
const TAPE_SIZE: [f32; 2] = [0.066, 0.118];
const DECK_LABEL: Vec3 = vec3(0.0647, 0.0847, 0.0578);
const DECK_SIZE: [f32; 2] = [0.0362, 0.0285];
/// The reels painted on the boombox's tape, and where they are on its texture.
const PAINTED: [(Vec3, [f32; 2]); 2] =
    [(vec3(0.0444, 0.0888, 0.0576), [0.3277, 0.8824]), (vec3(0.0826, 0.0888, 0.0576), [0.3752, 0.8824])];
const PAINTED_SIZE: f32 = 0.0098;
const SPEAKERS: [Vec3; 2] = [vec3(-0.1997, 0.0741, 0.0619), vec3(0.1997, 0.0741, 0.0619)];

/// Where the camera and the lights are for each player.
struct Scene {
    look: Vec3,
    around: f32,
    above: f32,
    far: f32,
    /// How wide the player is next to its height, to keep all of it in view.
    wide: f32,
    key: Vec3,
    rim: Vec3,
    /// Which way round the studio is.
    spin: f32,
    /// Half the size of the dark under it.
    under: [f32; 2],
}

fn scene(player: Player) -> Scene {
    let deck = Scene {
        look: vec3(0.0, 0.065, 0.01),
        around: 0.16,
        above: 0.86,
        far: 0.98,
        wide: 1.36,
        key: vec3(-0.55, 0.95, -0.35),
        rim: vec3(0.75, 0.45, -0.65),
        spin: 2.2,
        under: [0.452 / 1.2, 0.351 / 1.2],
    };
    match player {
        Player::Turntable => deck,
        Player::Walkman => {
            Scene { look: vec3(0.0, 0.05, 0.0), around: 0.3, above: 0.95, far: 0.95, wide: 1.1, under: [0.25, 0.32], ..deck }
        }
        Player::Cd => Scene { look: vec3(0.0, 0.08, 0.0), around: 0.35, above: 0.72, wide: 1.2, under: [0.31, 0.31], ..deck },
        Player::Boombox => Scene {
            look: vec3(0.0, 0.12, 0.0),
            around: 0.28,
            above: 0.5,
            far: 1.02,
            wide: 1.45,
            key: vec3(-0.6, 0.75, 0.7),
            spin: 3.4,
            under: [0.42, 0.12],
            ..deck
        },
    }
}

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
    player: Player,
    look: Look,
    /// How loud the music is, from 0 to 1, and how far the speakers have moved.
    loud: f32,
    push: f32,
    lit: [u32; 4],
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
    /// Holding the picture still, for the 3D-off switch.
    frozen: bool,
}

impl Motion {
    fn set(&mut self, look: Look) {
        if look == self.look {
            return;
        }
        if self.frozen {
            // A still picture has no time for taking a record off, so it jumps straight to the new one.
            self.shown = look.key.clone();
            self.look = look;
            self.change = None;
            self.undressed = true;
            return;
        }
        if look.key != self.shown && (self.change.is_none() || look.key != self.look.key) {
            // Skip taking the old record off when there is none.
            self.change = Some(match self.player {
                Player::Turntable if self.shown.is_none() && self.yaw > -0.05 => 1.5,
                // Time for the lid to open.
                _ if self.shown.is_none() && self.player != Player::Turntable => 1.0,
                _ => 0.0,
            });
        } else if look.key == self.shown {
            self.undressed = true;
        }
        self.look = look;
        self.awake = 2.5;
    }

    fn moving(&self) -> bool {
        !self.frozen && (self.awake > 0.0 || self.look.spinning || self.speed > 0.001 || self.change.is_some())
    }

    /// Moves everything along, and says where each part goes and whether shadows changed.
    fn step(&mut self, dt: f32, progress: f32) -> ([Mat4; 8], bool) {
        if self.player != Player::Turntable {
            return self.step_other(dt, progress);
        }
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
            Mat4::IDENTITY,
            Mat4::IDENTITY,
            Mat4::IDENTITY,
        ];
        (parts, moved)
    }

    /// The same for a player without an arm.
    fn step_other(&mut self, dt: f32, progress: f32) -> ([Mat4; 8], bool) {
        self.awake -= dt;
        let (mut height, mut open, moved) = (0.0, false, self.change.is_some());
        if let Some(t) = self.change.as_mut() {
            *t += dt;
            let t = *t;
            if t >= 1.5 && self.shown != self.look.key {
                self.shown = self.look.key.clone();
                self.undressed = true;
            }
            height = if t < 1.5 { smooth(t, 0.5, 1.5) } else { 1.0 - smooth(t, 1.6, 2.5) };
            open = t < 2.5;
            if t > 3.4 {
                self.change = None;
            }
            self.awake = 2.5;
        }
        for (view, want) in self.view.iter_mut().zip(self.want) {
            *view = ease(*view, want, dt, 0.35);
        }
        // `yaw` is how far the Walkman's lid is open.
        self.yaw = ease(self.yaw, if open { 1.0 } else { 0.0 }, dt, 0.16);
        let playing = self.look.spinning && self.change.is_none() && self.shown.is_some();
        let speed = match self.player {
            _ if !playing => 0.0,
            Player::Cd => 7.0,
            _ => 1.6,
        };
        self.speed = ease(self.speed, speed, dt, 0.5);
        self.turn = (self.turn - self.speed * dt) % (200.0 * PI);
        self.push = ease(self.push, if playing { self.loud } else { 0.0 }, dt, 0.05);

        let away = vec3(-smooth(height, 0.25, 1.0) * 1.05, smooth(height, 0.0, 0.4) * 0.16, 0.0);
        let mut parts = [Mat4::IDENTITY; 8];
        parts[TABLE as usize] = Mat4::from_scale(Vec3::splat(1.5 / RANGE));
        let about = |at: Vec3, m: Mat4| Mat4::from_translation(at) * m * Mat4::from_translation(-at);
        match self.player {
            Player::Cd => {
                // Towards the front too, clear of the open lid.
                let away = away + Vec3::Z * smooth(height, 0.0, 0.3) * 0.12;
                parts[RECORD as usize] = Mat4::from_translation(away) * about(DISC, Mat4::from_rotation_y(self.turn));
            }
            Player::Boombox => {
                for (part, (at, _)) in SPINDLES.into_iter().zip(PAINTED) {
                    parts[part as usize] = about(at, Mat4::from_rotation_z(self.turn));
                }
                for (part, at) in [LEFT, RIGHT].into_iter().zip(SPEAKERS) {
                    let grow = Vec3::splat(1.0 + self.push * 0.035);
                    parts[part as usize] = about(at, Mat4::from_scale(grow));
                }
                // The tape is behind a window, so the label slides out of view under its edge.
                let left = vec3(1.0, 1.0 - smooth(height, 0.0, 1.0), 1.0).max(Vec3::splat(0.001));
                let floor = DECK_LABEL - vec3(0.0, DECK_SIZE[1], 0.0);
                parts[RECORD as usize] = about(floor, Mat4::from_scale(left));
            }
            _ => {
                parts[LID as usize] = about(LID_HINGE, Mat4::from_rotation_z(-1.75 * self.yaw));
                let tape = Mat4::from_translation(away);
                parts[RECORD as usize] = tape;
                // The fuller reel turns slower.
                let full = [1.5 - progress, 0.5 + progress];
                for i in 0..2 {
                    let turn = about(REELS[i], Mat4::from_rotation_y(self.turn / full[i].max(0.4)));
                    parts[SPINDLES[i] as usize] = turn;
                    parts[[LEFT, RIGHT][i] as usize] = tape * turn;
                }
            }
        }
        (parts, moved || self.yaw > 0.001)
    }

    /// Whether a part is there to be seen at all.
    fn visible(&self, part: u32) -> bool {
        let held = match self.player {
            Player::Walkman => [LEFT, RIGHT, RECORD].contains(&part),
            Player::Boombox => SPINDLES.contains(&part) || part == RECORD,
            _ => part == RECORD,
        };
        !held || self.record_visible()
    }

    fn record_visible(&self) -> bool {
        self.shown.is_some() && !self.change.is_some_and(|t| (1.45..1.5).contains(&t))
    }

    fn camera(&self, [width, height]: [f32; 2], inset: f32) -> (Mat4, Vec3) {
        let open = (width - inset).max(200.0);
        // Far enough back that the whole deck fits the space beside the text.
        let s = scene(self.player);
        let far = s.far * (s.wide / (open / height)).max(1.0);
        let around = s.around + self.view[0] * 0.75;
        let above = (s.above - self.view[1] * 0.42).max(0.06);
        let eye =
            vec3(around.sin() * above.cos() * far, 0.07 + above.sin() * far, around.cos() * above.cos() * far);
        let view = Mat4::look_at_rh(eye, s.look, Vec3::Y);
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
    /// The main lamp, and how far round the studio is turned.
    key: [f32; 4],
    rim: [f32; 4],
    /// Which bars of the CD player's display are lit.
    lit: [u32; 4],
    parts: [Mat4; 8],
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
    /// How much of a rainbow it throws back, like a CD.
    rainbow: f32,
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
    rainbow: 0.0,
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
    casts: bool,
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
    /// Windows, drawn last because they're see-through.
    glass: Vec<Thing>,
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
        multisample: wgpu::MultisampleState {
            count: kind.samples,
            alpha_to_coverage_enabled: kind.samples > 1 && !kind.blend,
            ..Default::default()
        },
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

/// Rings around the middle of a record. A ring from zero is a disc.
fn rings(gpu: &RenderState, middle: Vec3, rings: &[[f32; 2]]) -> Mesh {
    const STEPS: u32 = 128;
    let (mut vertices, mut indices) = (vec![], vec![]);
    for [inner, outer] in rings {
        let first = vertices.len() as u32;
        for i in 0..=STEPS {
            let (z, x) = (i as f32 / STEPS as f32 * 2.0 * PI).sin_cos();
            for r in [*inner, *outer] {
                let uv = [x, z].map(|v| 0.5 + v * r / outer * 0.5);
                vertices.push(point(middle + vec3(x * r, 0.0, z * r), uv));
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
    Thing { mesh, casts: true, material, uniform }
}

/// The bars to light for the track number, then for minutes and seconds.
fn display(track: Option<usize>, seconds: f64) -> [u32; 4] {
    const BARS: [u32; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
    let s = (seconds.max(0.0) as usize).min(5999);
    let time = [s / 600, s / 60 % 10, s % 60 / 10, s % 10];
    let time = time.iter().enumerate().fold(0, |all, (i, d)| all | BARS[*d] << (i * 7));
    [track.map_or(0x40, |t| BARS[(t + 1) % 10]), time, 0, 0]
}

/// Goes through a model packed by one of the scripts in tools, piece by piece.
fn unpack(gpu: &RenderState, model: &[u8], mut each: impl FnMut(Mesh, u32, u32)) {
    let word = |at: usize| u32::from_le_bytes([model[at], model[at + 1], model[at + 2], model[at + 3]]);
    let mut at = 4;
    for _ in 0..word(0) {
        let [part, kind, vertices, indices] = [0, 4, 8, 12].map(|o| word(at + o));
        let split = at + 16 + vertices as usize * size_of::<Vertex>();
        let end = split + indices as usize * 4;
        each(mesh(gpu, part, &model[at + 16..split], &model[split..end]), part, kind);
        at = end;
    }
}

/// A flat label showing the middle of a square picture. `across` and `down` reach from its middle to its edges.
fn sticker(gpu: &RenderState, part: u32, middle: Vec3, across: Vec3, down: Vec3) -> Mesh {
    let (w, h) = (across.length(), down.length());
    let (u, v) = ((w / h).min(1.0) / 2.0, (h / w).min(1.0) / 2.0);
    let normal = down.cross(across).normalize().to_array().map(|v| (v * 127.0) as i8);
    let corner = |x: f32, y: f32| Vertex {
        normal: [normal[0], normal[1], normal[2], 0],
        ..point(middle + across * x + down * y, [0.5 + u * x, 0.5 + v * y])
    };
    let corners = [corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0)];
    mesh(gpu, part, cast_slice(&corners), cast_slice(&[0u32, 1, 2, 0, 2, 3]))
}

/// A round piece of the boombox's texture, facing forward, that can turn.
fn reel(gpu: &RenderState, part: u32, middle: Vec3, uv: [f32; 2]) -> Mesh {
    // How big the texture is next to the boombox.
    let scale = 1.0 / (1.0746 * 0.75);
    let forward = |v: Vertex| Vertex { normal: [0, 0, 127, 0], ..v };
    let (mut vertices, mut indices) = (vec![forward(point(middle, uv))], vec![]);
    for i in 0..48u32 {
        let (y, x) = (i as f32 / 48.0 * 2.0 * PI).sin_cos();
        let [x, y] = [x, y].map(|v| v * PAINTED_SIZE);
        vertices.push(forward(point(middle + vec3(x, y, 0.0), [uv[0] + x * scale, uv[1] - y * scale])));
        indices.extend([0, i + 1, (i + 1) % 48 + 1]);
    }
    mesh(gpu, part, cast_slice(&vertices), cast_slice(&indices))
}

/// Cuts the holes for the reels out of a tape's label, and rounds its corners.
fn punch(art: Option<RgbaImage>, player: Player) -> RgbaImage {
    let mut art = art.unwrap_or_else(|| RgbaImage::from_pixel(1024, 1024, image::Rgba([255; 4])));
    let (size, holes, radius) = if player == Player::Walkman {
        (TAPE_SIZE, REELS.map(|r| [r.x - TAPE_LABEL.x, r.z - TAPE_LABEL.z]), 0.0185)
    } else {
        (DECK_SIZE, PAINTED.map(|(at, _)| [at.x - DECK_LABEL.x, DECK_LABEL.y - at.y]), PAINTED_SIZE - 0.0006)
    };
    let whole = size[0].max(size[1]) * 2.0;
    let side = art.width() as f32;
    let round = whole * 0.03;
    for (x, y, px) in art.enumerate_pixels_mut() {
        let [x, y] = [x, y].map(|v| ((v as f32 + 0.5) / side - 0.5) * whole);
        let hole = holes.iter().map(|h| (x - h[0]).hypot(y - h[1]) - radius).fold(f32::MAX, f32::min);
        let edge = [x.abs() - size[0] + round, y.abs() - size[1] + round].map(|v| v.max(0.0));
        let inside = hole.min(round - edge[0].hypot(edge[1]));
        // A soft edge, for the shader to sharpen.
        px.0[3] = ((inside / whole * side / 8.0 + 0.5).clamp(0.0, 1.0) * 255.0) as u8;
    }
    art
}

impl Drop for Stage {
    fn drop(&mut self) {
        if let Some(id) = &self.texture {
            self.gpu.renderer.write().free_texture(id);
        }
    }
}

impl Stage {
    /// Slow enough to do away from the window's thread.
    pub fn load(gpu: RenderState, player: Player) -> anyhow::Result<Self> {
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
        let under = scene(player).under;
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
        let blank = [&level, &even, &white];
        let (mut things, mut lamps, mut glass) = (vec![], vec![], vec![]);
        if player == Player::Turntable {
            let brushed = bumps(include_bytes!("../../assets/brushed_normal.webp"))?;
            let plastic = bumps(include_bytes!("../../assets/plastic_normal.webp"))?;
            let vinyl = bumps(include_bytes!("../../assets/record_normal.webp"))?;
            let chrome_wear = wear(include_bytes!("../../assets/chrome_rough.webp"))?;
            let plate_wear = wear(include_bytes!("../../assets/plate_rough.webp"))?;
            let plastic_wear = wear(include_bytes!("../../assets/plastic_rough.webp"))?;
            let rubber_wear = wear(include_bytes!("../../assets/rubber_rough.webp"))?;
            unpack(&gpu, include_bytes!("../../assets/deck.bin"), |mesh, part, kind| {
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
            });
        } else if player == Player::Cd {
            unpack(&gpu, include_bytes!("../../assets/cd.bin"), |mesh, _, kind| {
                let shiny = |color, rough| Material { color: grey(color), rough, coat: 0.6, coat_rough: 0.08, ..PLAIN };
                let steel = Material { color: grey(0.5), metal: 1.0, rough: 0.28, ..PLAIN };
                let jack = |r, g, b| Material { color: [r, g, b, 1.0], ..shiny(0.0, 0.2) };
                // In the order of the list in tools/bake-players.mjs.
                let material = match kind {
                    0 => Material { color: [0.33, 0.34, 0.36, 1.0], metal: 0.35, ..shiny(0.0, 0.4) },
                    1 => shiny(0.012, 0.42),
                    2 => steel,
                    3 => Material { color: grey(0.03), rough: 0.6, ..PLAIN },
                    4 => Material { color: [0.006, 0.008, 0.008, 1.0], rough: 0.5, specular: 0.3, ..PLAIN },
                    5 => {
                        lamps.push(things.len());
                        Material { kind: 6, ..PLAIN }
                    }
                    6 => {
                        let window = Material { color: [0.03, 0.035, 0.04, 0.22], rough: 0.08, specular: 0.35, kind: 5, ..PLAIN };
                        return glass.push(thing(&gpu, &material_layout, mesh, window, blank));
                    }
                    7 => Material { color: [0.12, 0.05, 0.2, 1.0], ..shiny(0.0, 0.1) },
                    8 => jack(0.0, 0.107, 0.0),
                    _ => jack(0.001, 0.116, 0.274),
                };
                things.push(thing(&gpu, &material_layout, mesh, material, blank));
            });
            let silver = Material { color: grey(0.75), metal: 1.0, rough: 0.16, rainbow: 1.0, ..PLAIN };
            let bare = rings(&gpu, DISC, &[[DISC_HOLE, DISC_PRINT], [DISC_EDGE - 0.004, DISC_EDGE]]);
            things.push(thing(&gpu, &material_layout, bare, silver, blank));
        } else {
            let tape = player == Player::Walkman;
            let [bin, paint, bump, rough]: [&[u8]; 4] = if tape {
                [
                    include_bytes!("../../assets/walkman.bin"),
                    include_bytes!("../../assets/walkman_diff.webp"),
                    include_bytes!("../../assets/walkman_normal.webp"),
                    include_bytes!("../../assets/walkman_rough.webp"),
                ]
            } else {
                [
                    include_bytes!("../../assets/boombox.bin"),
                    include_bytes!("../../assets/boombox_diff.webp"),
                    include_bytes!("../../assets/boombox_normal.webp"),
                    include_bytes!("../../assets/boombox_rough.webp"),
                ]
            };
            let (paint, bump, rough) = (upload(&gpu, &picture(paint)?, &[0, 1, 2, 3], four), bumps(bump)?, wear(rough)?);
            let reels = if tape { &[][..] } else { &PAINTED[..] };
            for ((at, uv), part) in reels.iter().zip(SPINDLES) {
                let skin = Material { metal: 1.0, ..PLAIN };
                things.push(thing(&gpu, &material_layout, reel(&gpu, part, *at, *uv), skin, [&level, &rough, &paint]));
            }
            if !tape {
                // An empty slot, over the tape that's painted on.
                let [x, y] = DECK_SIZE.map(|v| v + 0.0008);
                let slot = DECK_LABEL - Vec3::Z * 0.0004;
                let slot = sticker(&gpu, BODY, slot, vec3(x, 0.0, 0.0), vec3(0.0, -y, 0.0));
                let dark = Material { color: grey(0.004), rough: 0.35, ..PLAIN };
                things.push(thing(&gpu, &material_layout, slot, dark, blank));
            }
            let grille = if tape { None } else { Some(picture(include_bytes!("../../assets/grille.webp"))?) };
            let grille = grille.map(|g| upload(&gpu, &g, &[0, 1, 2, 3], four));
            unpack(&gpu, bin, |mesh, _, kind| {
                let skin = Material { metal: 1.0, bump: 1.0, ..PLAIN };
                match (kind, &grille) {
                    (1, Some(grille)) => {
                        let wire = Material { metal: 1.0, rough: 0.45, kind: 4, ..PLAIN };
                        things.push(thing(&gpu, &material_layout, mesh, wire, [&level, &even, grille]));
                    }
                    (1 | 3, _) => {
                        let window = Material { color: [0.02, 0.022, 0.025, 0.16], rough: 0.07, kind: 5, ..PLAIN };
                        glass.push(thing(&gpu, &material_layout, mesh, window, blank));
                    }
                    _ => things.push(thing(&gpu, &material_layout, mesh, skin, [&bump, &rough, &paint])),
                }
            });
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
        let [x, z] = under;
        let under = quad(&gpu, BODY, x, z, 0.0006);
        let ground = [
            thing(&gpu, &material_layout, quad(&gpu, TABLE, RANGE, RANGE, 0.0), table, [&grain, &wood_wear, &wood]),
            thing(&gpu, &material_layout, under, gathered, [&level, &even, &white]),
        ];
        let paper = match player {
            Player::Turntable => rings(&gpu, SPINDLE + vec3(0.0, 0.0004, 0.0), &[[0.0, LABEL]]),
            Player::Cd => rings(&gpu, DISC, &[[DISC_PRINT, DISC_EDGE - 0.004]]),
            Player::Walkman => sticker(&gpu, RECORD, TAPE_LABEL, vec3(TAPE_SIZE[0], 0.0, 0.0), vec3(0.0, 0.0, TAPE_SIZE[1])),
            Player::Boombox => sticker(&gpu, RECORD, DECK_LABEL, vec3(DECK_SIZE[0], 0.0, 0.0), vec3(0.0, -DECK_SIZE[1], 0.0)),
        };
        let label = thing(&gpu, &material_layout, paper, PLAIN, blank);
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
            glass,
            lamps,
            label,
            label_art: None,
            gaps: None,
            target: None,
            texture: None,
            motion: Motion { player, awake: 2.5, ..Default::default() },
            drawn: false,
            gpu,
        })
    }

    /// The level of the music in dB, with the track and how many seconds into it.
    pub fn hear(&mut self, level: f32, track: Option<usize>, seconds: f64) {
        self.motion.loud = ((level + 40.0) / 40.0).clamp(0.0, 1.0);
        self.motion.lit = if self.motion.look.key.is_some() { display(track, seconds) } else { [0; 4] };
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

    /// Holds the picture as it is, so nothing redraws. Record changes still redraw once.
    pub fn freeze(&mut self) {
        self.motion.frozen = true;
    }

    pub fn thaw(&mut self) {
        if self.motion.frozen {
            self.motion.frozen = false;
            self.motion.awake = 2.5;
        }
    }

    /// Puts the current record's label and gaps on it.
    fn dress(&mut self) {
        let [level, even, white] = &self.blank;
        let color = if self.label_art.is_some() { [1.0; 4] } else { linear(self.motion.look.accent) };
        let four = wgpu::TextureFormat::Rgba8UnormSrgb;
        let player = self.motion.player;
        let art = match (&self.label_art, player) {
            (art, Player::Walkman | Player::Boombox) => Some(punch(art.clone(), player)),
            (art, _) => art.clone(),
        };
        let art = art.map(|a| upload(&self.gpu, &a, &[0, 1, 2, 3], four));
        let paper = match player {
            Player::Cd => Material { color, rough: 0.35, coat: 0.8, coat_rough: 0.1, rainbow: 0.12, ..PLAIN },
            Player::Walkman | Player::Boombox => Material { color, rough: 0.55, kind: 4, ..PLAIN },
            _ => Material { color, rough: 0.55, ..PLAIN },
        };
        self.gpu.queue.write_buffer(&self.label.uniform, 0, bytes_of(&paper));
        let [a, b, c] = [level, even, art.as_ref().unwrap_or(white)].map(wgpu::BindingResource::TextureView);
        self.label.material =
            group(&self.gpu, &self.material_layout, &[self.label.uniform.as_entire_binding(), a, b, c]);
        if player != Player::Turntable {
            return;
        }
        let gaps: Vec<_> = (self.motion.look.gaps.iter())
            .map(|g| LEAD_IN + (RUN_OUT - LEAD_IN) * g)
            .map(|r| [r - 0.0004, r + 0.0004])
            .collect();
        self.gaps = (!gaps.is_empty()).then(|| {
            let dark = Material { color: grey(0.0009), rough: 0.7, ..PLAIN };
            thing(&self.gpu, &self.material_layout, rings(&self.gpu, SPINDLE + vec3(0.0, 0.00015, 0.0), &gaps), dark, [level, even, white])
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
        if !self.motion.moving() && self.drawn && !self.motion.undressed {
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
        let s = scene(self.motion.player);
        let shadow = Mat4::perspective_rh(1.5, 1.0, 0.4, 2.0) * Mat4::look_at_rh(s.key, vec3(0.0, 0.08, 0.0), Vec3::Y);
        let (key, rim) = (s.key.extend(s.spin).to_array(), s.rim.extend(1.0).to_array());
        let globals = Globals { view, shadow, eye: eye.extend(1.0).to_array(), accent, key, rim, lit: self.motion.lit, parts };
        self.gpu.queue.write_buffer(&self.globals, 0, bytes_of(&globals));
        let bright = if self.motion.look.spinning { 1.6 } else { 0.35 };
        let kind = if self.motion.player == Player::Cd { 6 } else { 0 };
        let lamp =
            Material { kind, color: grey(0.0), glow: accent.map(|v| v * bright), rough: 0.79, specular: 0.0, ..PLAIN };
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
            for t in self.things.iter().filter(|t| t.casts && t.mesh.part != RECORD) {
                draw(&mut p, &t.mesh);
            }
        }
        let mut p = pass(&mut encoder, Some((&target.many, Some(&target.color))), Some(&target.depth));
        p.set_bind_group(0, &self.scene_group, &[]);
        p.set_pipeline(&self.solid);
        for t in self.things.iter().chain([&self.label]).chain(&self.gaps) {
            if self.motion.visible(t.mesh.part) {
                p.set_bind_group(1, &t.material, &[]);
                draw(&mut p, &t.mesh);
            }
        }
        p.set_pipeline(&self.clear);
        for t in self.ground.iter().chain(&self.glass) {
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
    #[test]
    fn the_display_shows_the_track_and_time() {
        for (track, seconds, lit) in [
            (Some(2), 83.0, [0x4f, 0x3f | 0x06 << 7 | 0x5b << 14 | 0x4f << 21]),
            (None, 0.0, [0x40, 0x3f | 0x3f << 7 | 0x3f << 14 | 0x3f << 21]),
        ] {
            assert_eq!(display(track, seconds)[..2], lit, "{track:?} {seconds}");
        }
    }

    #[test]
    fn a_change_swaps_the_tape_or_disc_and_ends() {
        for player in [Player::Walkman, Player::Cd, Player::Boombox] {
            let mut m = Motion { player, ..Default::default() };
            for key in ["a", "b"] {
                m.set(Look { key: Some(key.into()), spinning: true, ..Default::default() });
                for _ in 0..300 {
                    m.step(0.02, 0.0);
                }
                assert_eq!(m.shown.as_deref(), Some(key), "{player:?}");
                assert!(m.change.is_none() && m.yaw < 0.01 && m.speed > 1.0, "{player:?}");
            }
        }
    }

    /// For looking at the picture on its own: STAGE_PLAYER=cd STAGE_PICTURE=stage.png cargo test draws -- --ignored
    #[test]
    #[ignore = "needs a graphics card"]
    fn draws_a_picture() {
        let player = Player::named(&std::env::var("STAGE_PLAYER").unwrap_or_default());
        let instance = wgpu::Instance::default();
        let adapter = futures::executor::block_on(instance.request_adapter(&Default::default())).unwrap();
        let limits = wgpu::DeviceDescriptor { required_limits: adapter.limits(), ..Default::default() };
        let (device, queue) = futures::executor::block_on(adapter.request_device(&limits)).unwrap();
        let renderer = eframe::egui_wgpu::Renderer::new(&device, COLOR, Default::default());
        let renderer = std::sync::Arc::new(egui::mutex::RwLock::new(renderer));
        let gpu =
            RenderState { adapter, available_adapters: vec![], instance, device, queue, target_format: COLOR, renderer };
        let mut stage = Stage::load(gpu.clone(), player).unwrap();
        if let Ok(cover) = std::env::var("STAGE_COVER") {
            stage.set_label(Some(super::super::art::cover_label(&image::open(cover).unwrap().into_rgba8())));
        }
        let accent = Color32::from_rgb(0xe8, 0xb4, 0xb4);
        stage.set(Look { key: Some("a".into()), spinning: true, gaps: vec![0.3, 0.6], accent });
        let big = if std::env::var("STAGE_BIG").is_ok() { 2 } else { 1 };
        let frames = std::env::var("STAGE_FRAMES").map_or(400, |f| f.parse().unwrap());
        let size = [1608 * big, 1192 * big];
        for _ in 0..frames {
            stage.hear(0.0, Some(2), 83.0); // as loud as it gets
            stage.draw(size, 540.0 * big as f32, 0.0, 0.02);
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
