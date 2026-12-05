//! Overhead command view: a tilted strategy camera over the player's area with a
//! resident roster, box selection, control groups and guard posts placed on the
//! ground singly or as a formation line.
//! The renderer reads `camera` while a view is open; all input arrives through egui.
//! Camera easing and order pings use egui's frame time: presentation only, never
//! fed to the simulation.
use super::presentation as style;
use crate::player::Player;
use crate::world::World;
use crate::world::adventure::wildlife::vehicle;
use crate::world::farming::jobs;
use crate::world::travel::{self, trades};
use glam::{DVec3, Mat4, Vec3, Vec4Swizzles};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Camera pitch below the horizon at the closest and farthest zoom, radians:
/// low and wide up close, close to top-down far out.
const PITCH_NEAR: f32 = -0.80;
const PITCH_FAR: f32 = -1.20;
pub const FOV_DEGREES: f32 = 55.0;
const MIN_HEIGHT_M: f32 = 6.0;
const MAX_HEIGHT_M: f32 = 90.0;
/// The focus stays over terrain the player keeps loaded.
const PAN_LIMIT_M: f32 = 64.0;
const PICK_PX: f32 = 22.0;
/// Pointer travel that turns a press into a box or line drag.
const DRAG_PX: f32 = 6.0;
/// Edge band that scrolls the camera.
const EDGE_PX: f32 = 8.0;
const ROSTER_ROWS: usize = 24;
/// First-person post rings are drawn within this distance.
const NEAR_POSTS_M: f32 = 24.0;
/// Spacing between formation slots, metres.
const SLOT_SPACING_M: f32 = 3.0;
/// One formation order holds at most this many slots.
const MAX_PREVIEW: usize = 64;
const DOUBLE_TAP_S: f64 = 0.35;
const PING_S: f32 = 0.7;

thread_local! {
    /// Control groups outlive one opening of the view; session only, never saved.
    static GROUPS: RefCell<[Vec<u32>; 9]> = RefCell::new(Default::default());
}

#[derive(Clone, Debug)]
pub struct View {
    focus_m: DVec3,
    height_m: f32,
    target_height_m: f32,
    yaw: f32,
    target_yaw: f32,
    pan_velocity: Vec3,
    /// Ground point kept under the cursor while a zoom eases in.
    zoom_anchor: Option<DVec3>,
    /// Point the camera glides to after a centre or roster pick.
    glide: Option<DVec3>,
    pub selected: Vec<u32>,
    drag: Option<Drag>,
    pings: Vec<Ping>,
    last_group: Option<(usize, f64)>,
}

#[derive(Clone, Copy, Debug)]
enum Drag {
    Box { from: egui::Pos2 },
    Line { from: DVec3 },
}

#[derive(Clone, Copy, Debug)]
struct Ping {
    at: DVec3,
    age: f32,
    ok: bool,
}

/// True while a command view is open; read by the frame builder this frame.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

impl View {
    pub fn open(world: &World, player: &Player, select: Option<u32>) -> Self {
        let scale = f64::from(world.voxel_scale.meters());
        let feet = select.and_then(|id| vehicle::villager_feet(world, id)).map(Vec3::as_dvec3)
            .unwrap_or(feet_m(player, scale));
        Self {
            focus_m: feet, height_m: 26.0, target_height_m: 26.0, yaw: player.yaw, target_yaw: player.yaw,
            pan_velocity: Vec3::ZERO, zoom_anchor: None, glide: None,
            selected: select.into_iter().collect(), drag: None, pings: Vec::new(), last_group: None,
        }
    }

    /// Escape cancels a drag, then clears the selection, before it closes the view.
    pub fn escape(&mut self) -> bool {
        if self.drag.take().is_some() {
            return true;
        }
        if !self.selected.is_empty() {
            self.selected.clear();
            return true;
        }
        false
    }
}

fn feet_m(player: &Player, scale: f64) -> DVec3 {
    let feet = if player.precise_pos.as_vec3() == player.pos { player.precise_pos } else { player.pos.as_dvec3() };
    feet * scale
}

fn pitch(height_m: f32) -> f32 {
    let t = ((height_m - MIN_HEIGHT_M) / (MAX_HEIGHT_M - MIN_HEIGHT_M)).clamp(0.0, 1.0);
    PITCH_NEAR + (PITCH_FAR - PITCH_NEAR) * t.sqrt()
}

/// Eye (metres), forward and up for the overhead camera.
pub fn camera(view: &View, player: &Player) -> (DVec3, Vec3, Vec3) {
    let (sy, cy) = view.yaw.sin_cos();
    let (sp, cp) = pitch(view.height_m).sin_cos();
    let forward = player.gravity_frame * Vec3::new(sy * cp, sp, -cy * cp);
    let up = player.up_dir();
    let distance = f64::from(view.height_m / -sp);
    (view.focus_m - forward.as_dvec3() * distance, forward, up)
}

/// Camera-relative view-projection: points are offset by the eye before projecting.
fn view_proj(forward: Vec3, up: Vec3, fov_degrees: f32, aspect: f32) -> Mat4 {
    glam::camera::rh::proj::directx::perspective(fov_degrees.to_radians(), aspect.max(0.1), 0.1, 4000.0)
        * glam::camera::rh::view::look_to_mat4(Vec3::ZERO, forward, up)
}

fn project(vp: &Mat4, eye: DVec3, p: DVec3, rect: egui::Rect) -> Option<egui::Pos2> {
    let clip = *vp * (p - eye).as_vec3().extend(1.0);
    if clip.w <= 0.05 {
        return None;
    }
    let ndc = clip.xyz() / clip.w;
    Some(egui::pos2(rect.left() + (ndc.x * 0.5 + 0.5) * rect.width(), rect.top() + (0.5 - ndc.y * 0.5) * rect.height()))
}

fn cursor_ray(vp: &Mat4, pos: egui::Pos2, rect: egui::Rect) -> Vec3 {
    let x = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
    let y = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
    let inv = vp.inverse();
    let near = inv * glam::Vec4::new(x, y, 0.0, 1.0);
    let far = inv * glam::Vec4::new(x, y, 1.0, 1.0);
    (far.xyz() / far.w - near.xyz() / near.w).normalize_or_zero()
}

/// Standing spot (feet, metres) on the loaded block the ray hits.
fn ground(world: &World, eye_m: DVec3, dir: Vec3, up: Vec3) -> Option<DVec3> {
    let scale = f64::from(world.voxel_scale.meters());
    let reach = 400.0 / scale as f32;
    let (cell, _) = crate::world::raycast_loaded_block_precise(
        world, eye_m / scale, dir, reach, |c| world.resident_block(c))?;
    let top = cell.as_dvec3() + DVec3::new(0.5, 1.0, 0.5);
    Some(top * scale + up.as_dvec3() * 0.02)
}

pub(crate) fn status(world: &World, id: u32) -> &'static str {
    if world.travel.guard_posts.contains_key(&id) {
        "Guard"
    } else if world.travel.following == Some(id) {
        "Companion"
    } else if jobs::assigned(world, id) {
        "Settler"
    } else {
        "Resident"
    }
}

fn status_colour(status: &str) -> egui::Color32 {
    match status {
        "Guard" => style::JADE,
        "Companion" => style::AMBER,
        _ => style::MUTED,
    }
}

/// Ground slots of one formation order, row-major with `cols` slots per rank.
struct Formation {
    slots: Vec<(DVec3, bool)>,
    cols: usize,
    centre: DVec3,
    front: DVec3,
    back: DVec3,
}

/// A click (`to == None`) centres a compact block on `from`, its front across the
/// view; a drag spreads the front rank from `from` to `to`. Later ranks stack toward
/// the camera, so the formation faces away from it.
fn formation(world: &World, from: DVec3, to: Option<DVec3>, n: usize, up: DVec3, toward_camera: DVec3) -> Formation {
    let n = n.clamp(1, MAX_PREVIEW);
    let flat = |v: DVec3| v - up * v.dot(up);
    let back0 = flat(toward_camera).normalize_or_zero();
    let spacing = f64::from(SLOT_SPACING_M);
    let (centre, front, cols, step) = match to.map(|to| flat(to - from)).filter(|d| d.length() >= spacing) {
        Some(d) => {
            let len = d.length();
            let cols = ((len / spacing).floor() as usize + 1).clamp(1, n);
            let step = if cols > 1 { len / (cols - 1) as f64 } else { 0.0 };
            (from + d * 0.5, d / len, cols, step)
        }
        None => {
            let cols = ((n as f64).sqrt() * 1.6).ceil().max(1.0) as usize;
            (from, up.cross(back0).normalize_or_zero(), cols.min(n), spacing)
        }
    };
    let mut back = up.cross(front).normalize_or_zero();
    if back.dot(back0) < 0.0 {
        back = -back;
    }
    let slots = (0..n).map(|i| {
        let row = i / cols;
        let in_row = (n - row * cols).min(cols);
        let along = ((i % cols) as f64 - (in_row as f64 - 1.0) * 0.5) * step;
        settle(world, centre + front * along + back * (row as f64 * spacing), up, front, back)
    }).collect();
    Formation { slots, cols, centre, front, back }
}

/// Snaps a slot onto the ground, nudging it up to two steps to the nearest open spot.
fn settle(world: &World, p: DVec3, up: DVec3, front: DVec3, back: DVec3) -> (DVec3, bool) {
    const NUDGE: [(f64, f64); 13] = [(0.0, 0.0), (1.0, 0.0), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0),
        (1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0), (2.0, 0.0), (-2.0, 0.0), (0.0, 2.0), (0.0, -2.0)];
    let drop = |q: DVec3| ground(world, q + up * 6.0, -up.as_vec3(), up.as_vec3());
    for (dx, dy) in NUDGE {
        if let Some(g) = drop(p + front * dx * 1.2 + back * dy * 1.2)
            && vehicle::post_space(world, g.as_vec3())
        {
            return (g, true);
        }
    }
    (drop(p).unwrap_or(p), false)
}

/// Pairs units with slots without crossing paths: the units nearest the front fill
/// the front rank, and each rank is matched left to right.
fn assign(units: &[(u32, DVec3)], f: &Formation) -> Vec<(u32, (DVec3, bool))> {
    let mut order: Vec<(u32, DVec3)> = units.to_vec();
    order.sort_by(|a, b| a.1.dot(f.back).total_cmp(&b.1.dot(f.back)).then(a.0.cmp(&b.0)));
    let mut out = Vec::with_capacity(order.len());
    for (rank, chunk) in order.chunks_mut(f.cols.max(1)).enumerate() {
        chunk.sort_by(|a, b| a.1.dot(f.front).total_cmp(&b.1.dot(f.front)).then(a.0.cmp(&b.0)));
        for (k, &(id, _)) in chunk.iter().enumerate() {
            if let Some(&slot) = f.slots.get(rank * f.cols + k) {
                out.push((id, slot));
            }
        }
    }
    out
}

fn ring(painter: &egui::Painter, vp: &Mat4, eye: DVec3, centre: DVec3, frame: glam::Quat, radius: f32,
    rect: egui::Rect, stroke: egui::Stroke)
{
    const SEGMENTS: usize = 48;
    let mut points = Vec::with_capacity(SEGMENTS + 1);
    for i in 0..=SEGMENTS {
        let a = i as f32 / SEGMENTS as f32 * std::f32::consts::TAU;
        let offset = frame * Vec3::new(a.cos() * radius, 0.0, a.sin() * radius);
        match project(vp, eye, centre + offset.as_dvec3(), rect) {
            Some(p) => points.push(p),
            None => {
                if points.len() > 1 { painter.add(egui::Shape::line(std::mem::take(&mut points), stroke)); }
                points.clear();
            }
        }
    }
    if points.len() > 1 {
        painter.add(egui::Shape::line(points, stroke));
    }
}

fn diamond(painter: &egui::Painter, at: egui::Pos2, size: f32, fill: egui::Color32) {
    let pts = vec![at + egui::vec2(0.0, -size), at + egui::vec2(size, 0.0), at + egui::vec2(0.0, size), at + egui::vec2(-size, 0.0)];
    painter.add(egui::Shape::convex_polygon(pts, fill, egui::Stroke::new(1.0, style::INK)));
}

fn label(painter: &egui::Painter, at: egui::Pos2, text: &str, color: egui::Color32) {
    let font = egui::FontId::proportional(13.0);
    let galley = painter.layout_no_wrap(text.to_owned(), font, color);
    let rect = egui::Align2::CENTER_BOTTOM.anchor_size(at, galley.size()).expand2(egui::vec2(4.0, 1.0));
    painter.rect_filled(rect, 2.0, egui::Color32::from_black_alpha(170));
    painter.galley(rect.min + egui::vec2(4.0, 1.0), galley, color);
}

fn alpha(c: egui::Color32, a: u8) -> egui::Color32 {
    egui::Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

/// Guard post rings and markers.
fn draw_posts(painter: &egui::Painter, world: &World, vp: &Mat4, eye: DVec3, frame: glam::Quat, rect: egui::Rect,
    near: Option<f64>, selected: &[u32])
{
    let feet: std::collections::BTreeMap<u32, Vec3> = vehicle::resident_feet(world).into_iter().collect();
    for (&id, &post) in &world.travel.guard_posts {
        let post = post.as_dvec3();
        if near.is_some_and(|r| post.distance_squared(eye) > r * r) {
            continue;
        }
        let strong = selected.contains(&id);
        let a = if strong { 220 } else if near.is_some() { 90 } else { 150 };
        ring(painter, vp, eye, post, frame, travel::GUARD_RADIUS_M, rect, egui::Stroke::new(if strong { 2.0 } else { 1.5 }, alpha(style::JADE, a)));
        let Some(at) = project(vp, eye, post, rect) else { continue };
        if let Some(body) = feet.get(&id).map(|f| f.as_dvec3())
            && body.distance_squared(post) > 1.0
            && let Some(from) = project(vp, eye, body, rect)
        {
            painter.line_segment([from, at], egui::Stroke::new(1.0, alpha(style::JADE, a)));
        }
        diamond(painter, at, if strong { 6.0 } else { 4.5 }, alpha(style::JADE, 230));
    }
}

/// Posts each selected resident at its formation slot and reports the outcome once.
fn order_posts(world: &mut World, pings: &mut Vec<Ping>, orders: &[(u32, (DVec3, bool))]) {
    let mut posted = 0;
    let mut first_error = None;
    for &(id, (spot, valid)) in orders {
        let result = if valid { travel::post_guard(world, id, spot.as_vec3()) } else { Err("Post Blocked") };
        match result {
            Ok(()) => posted += 1,
            Err(e) => { first_error.get_or_insert(e); }
        }
        pings.push(Ping { at: spot, age: 0.0, ok: result.is_ok() });
    }
    let n = orders.len();
    if n > 1 {
        match first_error {
            None => world.expedition.say(format!("Guards Posted: {posted}")),
            Some(e) => world.expedition.say(format!("Guards Posted: {posted}/{n} · {e}")),
        }
    } else if let (Some(e), Some(&(_, (_, false)))) = (first_error, orders.first()) {
        world.expedition.say(e);
    }
}

fn centroid(points: impl Iterator<Item = DVec3>) -> Option<DVec3> {
    let (sum, n) = points.fold((DVec3::ZERO, 0usize), |(s, n), p| (s + p, n + 1));
    (n > 0).then(|| sum / n as f64)
}

/// Draws the open command view and applies its orders, or the first-person post
/// overlay when `overlay` is set and no view is open.
pub fn draw(ctx: &egui::Context, open: &mut Option<View>, world: &mut World, player: &Player,
    first_person_fov: f32, overlay: bool, network: bool)
{
    ACTIVE.store(open.is_some(), Ordering::Relaxed);
    let rect = ctx.content_rect();
    let aspect = rect.width() / rect.height().max(1.0);
    let frame = player.gravity_frame;
    let Some(view) = open.as_mut() else {
        if overlay && !world.travel.guard_posts.is_empty() {
            let scale = f64::from(world.voxel_scale.meters());
            let eye = player.precise_eye(world.voxel_scale) * scale;
            let vp = view_proj(player.forward_dir(), player.up_dir(), first_person_fov, aspect);
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("guard_posts_fp")));
            draw_posts(&painter, world, &vp, eye, frame, rect, Some(f64::from(NEAR_POSTS_M)), &[]);
        }
        return;
    };

    // ---- input snapshot (keys are ignored while a text field has focus) ----
    struct Keys { pan: [bool; 4], rot: [bool; 2], fast: bool, digit: Option<usize>, all: bool, centre: bool, home: bool, release: bool }
    let typing = ctx.egui_wants_keyboard_input();
    let (dt, time, keys, scroll, mods, pointer, focused) = ctx.input(|i| {
        let down = |a: egui::Key, b: egui::Key| !typing && (i.key_down(a) || i.key_down(b));
        const DIGITS: [egui::Key; 9] = [egui::Key::Num1, egui::Key::Num2, egui::Key::Num3, egui::Key::Num4, egui::Key::Num5,
            egui::Key::Num6, egui::Key::Num7, egui::Key::Num8, egui::Key::Num9];
        let keys = Keys {
            pan: [down(egui::Key::W, egui::Key::ArrowUp), down(egui::Key::S, egui::Key::ArrowDown),
                down(egui::Key::A, egui::Key::ArrowLeft), down(egui::Key::D, egui::Key::ArrowRight)],
            rot: [!typing && i.key_down(egui::Key::Q), !typing && i.key_down(egui::Key::E)],
            fast: i.modifiers.shift,
            digit: if typing { None } else { DIGITS.iter().position(|&k| i.key_pressed(k)) },
            all: !typing && i.modifiers.command && i.key_pressed(egui::Key::A),
            centre: !typing && i.key_pressed(egui::Key::Space),
            home: !typing && i.key_pressed(egui::Key::Home),
            release: !typing && (i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace)),
        };
        (i.stable_dt.min(0.1), i.time, keys, i.smooth_scroll_delta.y, i.modifiers, i.pointer.hover_pos(),
            i.viewport().focused.unwrap_or(true))
    });
    let ease = |rate: f32| 1.0 - (-dt * rate).exp();
    let up = player.up_dir();
    let up_d = up.as_dvec3();
    let scale = f64::from(world.voxel_scale.meters());
    let player_m = feet_m(player, scale);
    let residents = vehicle::resident_feet(world);
    view.selected.retain(|id| residents.iter().any(|r| r.0 == *id));

    // ---- camera: smoothed pan with edge scroll, eased rotate and zoom-to-cursor ----
    let flat = frame * Vec3::new(view.yaw.sin(), 0.0, -view.yaw.cos());
    let right = flat.cross(up).normalize_or_zero();
    let mut wish = Vec3::ZERO;
    if keys.pan[0] { wish += flat; }
    if keys.pan[1] { wish -= flat; }
    if keys.pan[2] { wish -= right; }
    if keys.pan[3] { wish += right; }
    if focused && let Some(p) = pointer.filter(|p| rect.contains(*p)) && !matches!(view.drag, Some(Drag::Line { .. })) {
        if p.x < rect.left() + EDGE_PX { wish -= right; }
        if p.x > rect.right() - EDGE_PX { wish += right; }
        if p.y < rect.top() + EDGE_PX { wish += flat; }
        if p.y > rect.bottom() - EDGE_PX { wish -= flat; }
    }
    if wish != Vec3::ZERO { view.glide = None; }
    let speed = view.height_m * 1.3 * if keys.fast { 2.5 } else { 1.0 };
    view.pan_velocity = view.pan_velocity.lerp(wish.normalize_or_zero() * speed, ease(12.0));
    view.focus_m += (view.pan_velocity * dt).as_dvec3();
    if keys.rot[0] { view.target_yaw -= 1.8 * dt; }
    if keys.rot[1] { view.target_yaw += 1.8 * dt; }
    view.yaw += (view.target_yaw - view.yaw) * ease(14.0);
    if let Some(to) = view.glide {
        view.focus_m += (to - view.focus_m) * f64::from(ease(8.0));
        if view.focus_m.distance_squared(to) < 0.01 { view.glide = None; }
    }

    let (eye0, forward0, _) = camera(view, player);
    let vp0 = view_proj(forward0, up, FOV_DEGREES, aspect);
    let response = egui::Area::new(egui::Id::new("command_view_ground"))
        .order(egui::Order::Background)
        .fixed_pos(rect.min)
        .show(ctx, |ui| ui.allocate_rect(rect, egui::Sense::click_and_drag()))
        .inner;
    if response.hovered() && scroll != 0.0 {
        view.target_height_m = (view.target_height_m * (1.0 - scroll * 0.0025).clamp(0.5, 1.5)).clamp(MIN_HEIGHT_M, MAX_HEIGHT_M);
        view.zoom_anchor = pointer.and_then(|p| ground(world, eye0, cursor_ray(&vp0, p, rect), up));
    }
    let before = view.height_m;
    view.height_m += (view.target_height_m - view.height_m) * ease(10.0);
    if let Some(anchor) = view.zoom_anchor {
        let offset = anchor - view.focus_m;
        let lateral = offset - up_d * offset.dot(up_d);
        view.focus_m += lateral * f64::from(1.0 - view.height_m / before.max(0.01));
        if (view.target_height_m - view.height_m).abs() < 0.05 { view.zoom_anchor = None; }
    }
    if response.dragged_by(egui::PointerButton::Middle) {
        let d = response.drag_delta();
        if mods.alt {
            view.target_yaw += d.x * 0.006;
            view.yaw = view.target_yaw;
        } else {
            let metres_per_px = view.height_m * 2.0 / rect.height().max(1.0);
            view.focus_m += ((-right * d.x + flat * d.y) * metres_per_px).as_dvec3();
            view.glide = None;
        }
    }
    // Clamp to the loaded area around the player, then settle onto the ground under the focus.
    let offset = view.focus_m - player_m;
    let lateral = offset - up_d * offset.dot(up_d);
    if lateral.length() > f64::from(PAN_LIMIT_M) {
        view.focus_m = player_m + up_d * offset.dot(up_d) + lateral.normalize() * f64::from(PAN_LIMIT_M);
    }
    if let Some(floor) = ground(world, view.focus_m + up_d * 48.0, -up, up) {
        let rise = (floor - view.focus_m).dot(up_d);
        view.focus_m += up_d * rise * f64::from(ease(6.0));
    }
    let (eye, forward, _) = camera(view, player);
    let vp = view_proj(forward, up, FOV_DEGREES, aspect);
    let toward_camera = -forward.as_dvec3();

    // ---- keyboard orders: control groups, select all, centre, release ----
    let screen = |feet: Vec3| project(&vp, eye, feet.as_dvec3() + up_d * 0.9, rect);
    let feet_of = |id: u32| residents.iter().find(|r| r.0 == id).map(|r| r.1.as_dvec3());
    if let Some(slot) = keys.digit {
        if mods.command {
            let ids = view.selected.clone();
            GROUPS.with(|g| g.borrow_mut()[slot] = ids);
        } else {
            let group: Vec<u32> = GROUPS.with(|g| g.borrow()[slot].clone()).into_iter()
                .filter(|id| feet_of(*id).is_some()).collect();
            if mods.shift {
                for id in group { if !view.selected.contains(&id) { view.selected.push(id); } }
            } else if !group.is_empty() {
                view.selected = group;
                let double = view.last_group.is_some_and(|(s, t)| s == slot && time - t < DOUBLE_TAP_S);
                if double { view.glide = centroid(view.selected.iter().filter_map(|&id| feet_of(id))); }
            }
            view.last_group = Some((slot, time));
        }
    }
    if keys.all {
        view.selected = residents.iter().map(|r| r.0).collect();
    }
    if keys.centre {
        view.glide = centroid(view.selected.iter().filter_map(|&id| feet_of(id))).or(Some(player_m));
    }
    if keys.home {
        view.glide = Some(player_m);
    }
    if keys.release {
        if network {
            world.expedition.say("Unavailable in Multiplayer");
        } else {
            let guards: Vec<u32> = view.selected.iter().copied().filter(|id| world.travel.guard_posts.contains_key(id)).collect();
            for &id in &guards { travel::release_guard(world, id); }
            if guards.len() > 1 { world.expedition.say(format!("Guards Released: {}", guards.len())); }
        }
    }

    // ---- mouse: pick, box select, post, formation line ----
    let press = ctx.input(|i| i.pointer.press_origin());
    let hovered_resident = pointer.filter(|_| view.drag.is_none() && response.hovered()).and_then(|cursor| {
        residents.iter().filter_map(|&(id, feet)| {
            let d = screen(feet)?.distance(cursor);
            (d < PICK_PX).then_some((d, id))
        }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id)| id)
    });
    // With a selection the ground under the cursor is the order target, even over
    // another resident.
    let hovered_ground = pointer.filter(|_| response.hovered() && !view.selected.is_empty())
        .and_then(|cursor| ground(world, eye, cursor_ray(&vp, cursor, rect), up));
    let ground_at = |w: &World, p: egui::Pos2| ground(w, eye, cursor_ray(&vp, p, rect), up);

    if response.drag_started_by(egui::PointerButton::Primary) && let Some(from) = press {
        view.drag = Some(Drag::Box { from });
    }
    if response.drag_started_by(egui::PointerButton::Secondary) && !view.selected.is_empty()
        && let Some(from) = press.and_then(|p| ground_at(world, p))
    {
        view.drag = Some(Drag::Line { from });
    }
    let click_select = |view: &mut View, hit: Option<u32>| match (hit, mods.shift || mods.command) {
        (Some(id), true) => {
            if let Some(i) = view.selected.iter().position(|&s| s == id) { view.selected.remove(i); } else { view.selected.push(id); }
        }
        (Some(id), false) => view.selected = vec![id],
        (None, true) => {}
        (None, false) => view.selected.clear(),
    };
    if response.double_clicked() && let Some(id) = hovered_resident {
        let kind = status(world, id);
        view.selected = residents.iter()
            .filter(|&&(r, feet)| status(world, r) == kind && screen(feet).is_some_and(|p| rect.contains(p)))
            .map(|r| r.0).collect();
    } else if response.clicked() {
        click_select(view, hovered_resident);
    }
    if response.drag_stopped_by(egui::PointerButton::Primary) && let Some(Drag::Box { from }) = view.drag.take() {
        let to = pointer.unwrap_or(from);
        let area = egui::Rect::from_two_pos(from, to);
        if area.width().max(area.height()) < DRAG_PX {
            let hit = residents.iter().filter_map(|&(id, feet)| {
                let d = screen(feet)?.distance(to);
                (d < PICK_PX).then_some((d, id))
            }).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, id)| id);
            click_select(view, hit);
        } else {
            if !(mods.shift || mods.command) { view.selected.clear(); }
            for &(id, feet) in &residents {
                if screen(feet).is_some_and(|p| area.contains(p)) && !view.selected.contains(&id) {
                    view.selected.push(id);
                }
            }
        }
    }
    let units: Vec<(u32, DVec3)> = view.selected.iter().filter_map(|&id| Some((id, feet_of(id)?))).collect();
    let mut order: Option<Formation> = None;
    if response.drag_stopped_by(egui::PointerButton::Secondary) && let Some(Drag::Line { from }) = view.drag.take() {
        let to = pointer.and_then(|p| ground_at(world, p));
        order = Some(formation(world, from, to, units.len(), up_d, toward_camera));
    } else if response.secondary_clicked() && let Some(spot) = hovered_ground {
        order = Some(formation(world, spot, None, units.len(), up_d, toward_camera));
    }
    if let Some(f) = order.filter(|_| !units.is_empty()) {
        if network {
            world.expedition.say("Unavailable in Multiplayer");
        } else {
            order_posts(world, &mut view.pings, &assign(&units, &f));
        }
    }
    for ping in &mut view.pings { ping.age += dt; }
    view.pings.retain(|p| p.age < PING_S);

    // ---- overlay ----
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Background, egui::Id::new("command_view_marks")));
    draw_posts(&painter, world, &vp, eye, frame, rect, None, &view.selected);
    if let Some(at) = project(&vp, eye, player_m, rect) {
        painter.circle(at, 6.0, style::PAPER, egui::Stroke::new(1.5, style::INK));
    }
    for &(id, feet) in &residents {
        let selected = view.selected.contains(&id);
        let hovered = hovered_resident == Some(id);
        if selected || hovered {
            let stroke = if selected { egui::Stroke::new(2.0, style::AMBER) } else { egui::Stroke::new(1.5, alpha(style::PAPER, 200)) };
            ring(&painter, &vp, eye, feet.as_dvec3() + up_d * 0.05, frame, 0.7, rect, stroke);
        }
        let Some(at) = project(&vp, eye, feet.as_dvec3(), rect) else { continue };
        painter.circle(at, 5.0, status_colour(status(world, id)), egui::Stroke::new(1.0, style::INK));
        if hovered || (selected && view.selected.len() <= 6) {
            let head = project(&vp, eye, feet.as_dvec3() + up_d * 2.1, rect).unwrap_or(at);
            label(&painter, head, trades::name(id), if selected { style::AMBER } else { style::PAPER });
        }
    }
    // Order preview: the line being dragged, or the slot under the cursor.
    let preview = match view.drag {
        Some(Drag::Line { from }) => Some(formation(world, from, pointer.and_then(|p| ground_at(world, p)), units.len(), up_d, toward_camera)),
        _ => hovered_ground.filter(|_| view.drag.is_none() && !units.is_empty())
            .map(|spot| formation(world, spot, None, units.len(), up_d, toward_camera)),
    };
    if let Some(f) = preview {
        let cap = travel::MAX_GUARDS.saturating_sub(world.travel.guard_posts.keys().filter(|id| !view.selected.contains(id)).count());
        let single = f.slots.len() == 1;
        for (i, &(spot, valid)) in f.slots.iter().enumerate() {
            let ok = valid && i < cap;
            let colour = if ok { style::AMBER } else { style::DANGER };
            let radius = if single { travel::GUARD_RADIUS_M } else { 0.8 };
            ring(&painter, &vp, eye, spot, frame, radius, rect, egui::Stroke::new(1.5, alpha(colour, if single { 255 } else { 200 })));
            if let Some(at) = project(&vp, eye, spot, rect) {
                diamond(&painter, at, if single { 5.0 } else { 3.5 }, colour);
            }
        }
        if !single && let (Some(a), Some(b)) = (project(&vp, eye, f.centre, rect),
            project(&vp, eye, f.centre - f.back * f64::from(SLOT_SPACING_M) * 1.5, rect))
        {
            painter.arrow(a, b - a, egui::Stroke::new(2.0, alpha(style::AMBER, 220)));
        }
    }
    for ping in &view.pings {
        let t = ping.age / PING_S;
        let colour = if ping.ok { crate::comfort::success_colour(style::JADE) } else { style::DANGER };
        let a = ((1.0 - t) * 230.0) as u8;
        ring(&painter, &vp, eye, ping.at, frame, 0.4 + t * 1.6, rect, egui::Stroke::new(2.0, alpha(colour, a)));
    }
    if let Some(Drag::Box { from }) = view.drag && let Some(to) = pointer {
        let area = egui::Rect::from_two_pos(from, to);
        painter.rect_filled(area, 0.0, alpha(style::AMBER, 28));
        painter.rect_stroke(area, 0.0, egui::Stroke::new(1.0, style::AMBER), egui::StrokeKind::Inside);
    }

    roster(ctx, view, world, &residents, player_m, network);
    egui::Area::new(egui::Id::new("command_view_keys"))
        .anchor(egui::Align2::CENTER_BOTTOM, egui::vec2(0.0, -64.0))
        .order(egui::Order::Foreground)
        .interactable(false)
        .show(ctx, |ui| {
            egui::Frame::new().fill(egui::Color32::from_black_alpha(170)).inner_margin(egui::Margin::symmetric(8, 4))
                .corner_radius(2.0).show(ui, |ui| {
                    let line = |ui: &mut egui::Ui, text: &str, colour: egui::Color32| {
                        ui.add(egui::Label::new(egui::RichText::new(text).color(colour).size(13.0))
                            .wrap_mode(egui::TextWrapMode::Extend));
                    };
                    ui.vertical_centered(|ui| {
                        if !view.selected.is_empty() {
                            line(ui, &format!("Selected: {}", view.selected.len()), style::AMBER);
                        }
                        line(ui, "[WASD] [Edge] Pan · [Shift] Fast · [Q] [E] [Alt+MMB] Rotate · [Wheel] Zoom · [Space] Focus · [Home] Player", style::PAPER);
                        line(ui, "[LMB] Select · [LMB Drag] Box · [RMB] Post · [RMB Drag] Line · [Ctrl+1-9] Set Group · [1-9] Group · [Del] Release · [F5] Close", style::PAPER);
                    });
                });
        });
}

fn roster(ctx: &egui::Context, view: &mut View, world: &mut World, residents: &[(u32, Vec3)], player_m: DVec3, network: bool) {
    let mut rows: Vec<(f64, u32, Vec3)> = residents.iter()
        .map(|&(id, feet)| (feet.as_dvec3().distance_squared(player_m), id, feet)).collect();
    rows.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    rows.truncate(ROSTER_ROWS);
    let groups = GROUPS.with(|g| g.borrow().clone());
    let additive = ctx.input(|i| i.modifiers.shift || i.modifiers.command);
    let mut release = Vec::new();
    egui::Window::new("Residents")
        .anchor(egui::Align2::LEFT_TOP, egui::vec2(12.0, 64.0))
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| {
            ui.set_min_width(240.0);
            ui.weak(format!("Guards {}/{}", world.travel.guard_posts.len(), travel::MAX_GUARDS));
            if rows.is_empty() {
                ui.weak("None Nearby");
            }
            egui::Grid::new("command_roster").num_columns(3).spacing(egui::vec2(10.0, 2.0)).show(ui, |ui| {
                for &(_, id, feet) in &rows {
                    let selected = view.selected.contains(&id);
                    if ui.selectable_label(selected, trades::name(id)).clicked() {
                        if additive {
                            if selected { view.selected.retain(|&s| s != id); } else { view.selected.push(id); }
                        } else {
                            view.selected = vec![id];
                            view.glide = Some(feet.as_dvec3());
                        }
                    }
                    let state = status(world, id);
                    ui.label(egui::RichText::new(state).color(status_colour(state)));
                    let tags: String = groups.iter().enumerate().filter(|(_, g)| g.contains(&id))
                        .map(|(i, _)| char::from(b'1' + i as u8)).collect();
                    ui.weak(tags);
                    ui.end_row();
                }
            });
            let guards: Vec<u32> = view.selected.iter().copied().filter(|id| world.travel.guard_posts.contains_key(id)).collect();
            if !guards.is_empty() {
                ui.separator();
                let text = if guards.len() == 1 { "Release Guard".to_owned() } else { format!("Release Guards: {}", guards.len()) };
                if ui.add_enabled(!network, egui::Button::new(text)).clicked() {
                    release = guards;
                }
            }
        });
    for &id in &release {
        travel::release_guard(world, id);
    }
    if release.len() > 1 {
        world.expedition.say(format!("Guards Released: {}", release.len()));
    }
}
