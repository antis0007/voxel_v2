//! Live fire appearance controls. Temperatures are Celsius from the thermal lattice.
use serde::{Deserialize, Serialize};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};
static CONFIG_PATH: LazyLock<String> = LazyLock::new(|| std::env::var("VOXEL_FIRE_STYLE_PATH").unwrap_or_else(|_| "assets/fire_style.ron".into()));
fn path() -> &'static str { CONFIG_PATH.as_str() }
static HELD_C: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

macro_rules! controls {
    ($( $name:ident: $value:expr, $lo:expr, $hi:expr, $label:expr; )*) => {
        #[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
        #[serde(default, deny_unknown_fields)]
        pub struct Settings { $(pub $name: f32,)* }
        impl Default for Settings { fn default() -> Self { Self { $($name: $value,)* } } }
        impl Settings {
            fn sanitize(mut self) -> Self { $(self.$name = if self.$name.is_finite() { self.$name.clamp($lo, $hi) } else { $value };)* self.hot_c = self.hot_c.max(self.cold_c + 1.0); self }
            fn sliders(&mut self, ui: &mut egui::Ui) { $(ui.add(egui::Slider::new(&mut self.$name, $lo..=$hi).text($label));)* }
        }
    }
}
controls! {
    height: 1.0, 0.3, 1.8, "Height";
    width: 1.0, 0.5, 1.6, "Width / overlap";
    fullness: 0.10, -0.2, 0.3, "Fullness";
    curl: 0.75, 0.0, 2.0, "Curl";
    flicker_rate: 1.0, 0.1, 3.0, "Flicker speed";
    pixel_m: 0.010, 0.004, 0.025, "Pixel size (m)";
    root_erosion: 0.24, 0.0, 0.7, "Root breakup";
    tip_erosion: 0.51, 0.2, 0.9, "Tip breakup";
    ember_size: 1.0, 0.1, 2.0, "Ember size";
    ember_speed: 1.0, 0.1, 3.0, "Ember speed";
    brightness: 1.0, 0.1, 3.0, "Brightness";
    temperature_response: 1.0, 0.0, 1.0, "Temperature response";
    cold_c: 300.0, 0.0, 800.0, "Low temperature (C)";
    hot_c: 1200.0, 801.0, 2500.0, "High temperature (C)";
    fallback_c: 900.0, 0.0, 2000.0, "Unrecorded torch (C)";
    palette_steps: 5.0, 2.0, 12.0, "Palette steps";
    detail_scale: 1.0, 0.3, 3.0, "Density detail";
    noise_speed: 1.0, 0.1, 3.0, "Rising flow speed";
    detachment: 0.75, 0.0, 2.0, "Upper wisp breakup";
}
struct State { settings: Settings, checked: Instant, modified: Option<SystemTime>, status: String }
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State {
    settings: Settings::default(), checked: Instant::now() - Duration::from_secs(1), modified: None, status: String::new(),
}));
fn lock_state() -> std::sync::MutexGuard<'static, State> { STATE.lock().unwrap_or_else(|e| e.into_inner()) }
pub fn snapshot() -> Settings {
    let mut state = lock_state();
    if state.checked.elapsed() >= Duration::from_millis(500) {
        state.checked = Instant::now();
        let modified = std::fs::metadata(path()).and_then(|m| m.modified()).ok();
        if modified != state.modified {
            state.modified = modified;
            match std::fs::read_to_string(path()).map_err(|e| e.to_string()).and_then(|s| ron::from_str::<Settings>(&s).map_err(|e| e.to_string())) {
                Ok(settings) => { state.settings = settings.sanitize(); state.status = "Settings reloaded".into(); }
                Err(error) => state.status = format!("Kept previous settings: {error}"),
            }
        }
    }
    state.settings
}
pub fn emission_scale(c: f32) -> f32 {
    let s = snapshot();
    let thermal = ((c-s.cold_c)/(s.hot_c-s.cold_c).max(1.0)).clamp(0.0,1.0);
    let response = 0.67 + (thermal-0.67)*s.temperature_response;
    s.brightness*(0.3+1.05*response)
}
pub fn fallback_temperature() -> f32 { snapshot().fallback_c }
pub fn temperature_at(world: &crate::world::World, cell: glam::IVec3) -> f32 {
    world.sandbox.cells.get(&(cell.x, cell.y, cell.z)).map_or_else(fallback_temperature, |c| c.temperature)
}
pub fn words(held_c: f32) -> [[f32; 4]; 5] {
    HELD_C.store(held_c.to_bits(), std::sync::atomic::Ordering::Relaxed);
    let s = snapshot();
    [[s.height,s.width,s.fullness,s.curl], [s.flicker_rate,s.pixel_m,s.root_erosion,s.tip_erosion],
     [s.ember_size,s.ember_speed,s.brightness,s.temperature_response], [s.cold_c,s.hot_c,s.fallback_c,held_c],
     [s.palette_steps.round(),s.detail_scale,s.noise_speed,s.detachment]]
}
/// Explicit review-only edits to real thermal records in the disposable torch fixture.
pub fn review_temperature(world: &mut crate::world::World, temperature: f32) {
    if crate::torch_review::mode() != "flames" { return; }
    for x in -2..=3 { for y in 100..=103 { for z in -1..=3 {
        let p = glam::IVec3::new(x,y,z);
        let block = world.get(p);
        if block != crate::world::BlockId::Air && !block.is_torch() { continue; }
        let mut cell = world.sandbox.cell(p); cell.temperature = temperature.clamp(0.0, 2000.0);
        world.sandbox.set(p, cell);
    } } }
    println!("[fire-review] thermal lattice set to {temperature:.0} C");
}
pub fn draw(ctx: &egui::Context, mut world: Option<&mut crate::world::World>) {
    if std::env::var_os("VOXEL_FIRE_TUNING").is_none() { return; }
    let mut settings = snapshot();
    let before = settings;
    let mut save = false;
    egui::Window::new("Fire tuning").default_pos([12.0, 70.0]).default_width(320.0).show(ctx, |ui| {
        ui.label("Live preview — save only when ready");
        ui.label(format!("Held rendering temperature: {:.0} C", f32::from_bits(HELD_C.load(std::sync::atomic::Ordering::Relaxed))));
        ui.small(path());
        egui::ScrollArea::vertical().max_height(540.0).show(ui, |ui| settings.sliders(ui));
        ui.horizontal(|ui| {
            save = ui.button("Save settings").clicked();
            if ui.button("Reset preview").clicked() { settings = Settings::default(); }
        });
        if crate::torch_review::mode() == "flames" {
            ui.separator(); ui.label("Disposable review scene: set actual cell temperature");
            ui.horizontal(|ui| { for c in [450.0,900.0,1200.0] { if ui.button(format!("{c:.0} C")).clicked() {
                if let Some(world) = world.as_deref_mut() { review_temperature(world, c); }
            } } });
        }
        ui.label(&lock_state().status);
    });
    if settings != before || save {
        let mut state = lock_state(); state.settings = settings.sanitize();
        if save && std::fs::metadata(path()).and_then(|m| m.modified()).ok() != state.modified {
            state.status = "File changed externally; reload before saving".into();
        } else if save {
            state.status = match ron::ser::to_string_pretty(&state.settings, ron::ser::PrettyConfig::default())
                .map_err(|e| e.to_string()).and_then(|s| std::fs::write(path(), s).map_err(|e| e.to_string())) {
                Ok(()) => format!("Saved {}", path()), Err(error) => format!("Save failed: {error}"),
            };
            state.modified = std::fs::metadata(path()).and_then(|m| m.modified()).ok();
        }
    }
}
