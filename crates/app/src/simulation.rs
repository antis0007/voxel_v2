//! Bounded fixed-step simulation. Wall-clock rendering never controls physics step size.
mod cellular;
pub mod noita_liquids;
pub(crate) mod controller_vm;
pub(crate) mod climate;
mod environment;
pub use environment::{env_far_prune_enabled, env_far_prune_stats, env_far_parked_stats, env_far_parked_digest, env_cost_by_far_prune_mode, set_env_far_prune, env_events_last_tick, env_quota_saturated, env_quota_totals, env_source_deferrals, env_cost_by_tier_mode, env_step_cost_us, env_sim_quota, env_sim_quota_carry_stats, env_sim_quota_reclaimed_slots, env_sim_quota_schedule_ab, env_sim_quota_stats, set_env_sim_quota, fixed_env_quota_enabled,set_fixed_env_quota, set_tiered_far_environment_cadence, tiered_far_env_catchups, tiered_far_env_drains, tiered_far_env_phase_check, tiered_far_env_solves, tiered_far_env_pulls, tiered_far_env_reschedules, tiered_far_env_schedule_ab, tiered_far_environment_cadence_enabled};
mod springs;
pub(crate) mod heat;
pub(crate) mod fixed;
pub(crate) mod thread;
pub(crate) mod cpu_region;
pub(crate) mod kernel_field;
pub(crate) mod tools;
pub(crate) mod residency;
pub(crate) mod detmath;
pub(crate) mod rigid;
pub(crate) mod sandbox;
pub(crate) mod storms;
mod thermal;
pub use cellular::{
    fast_pressure_head_bfs, fast_pressure_head_enabled, fast_pressure_head_skips,
    granular_cell_quota, granular_cells_deferred, granular_cells_last_tick, fixed_sand_quota_active,
    granular_effective_quota, granular_deferred_total, set_fixed_sand_quota,
    granular_quota_flag, granular_quota_tick_keyed, granular_saturated_ticks,
    granular_peak_per_tick, granular_quota_live_check, granular_wake_order_check,
    fluid_step_quota_flag, fluid_step_quota_active, fluid_grouped_steps, set_fluid_step_quota, fluid_quota_frames, fluid_rotated_deferred, fluid_quota_tick_report, grouped_frame_cost_report, probe_fluid_quota_ab, FLUID_STEP_CELLS, FLUID_STEP_DRAINAGE_CELLS,
    drainage_film_settle_flag, drainage_film_report, set_drainage_film_settle, drainage_film_quiet_wake,
    tiered_fluid_cadence_flag, set_tiered_fluid_cadence, tiered_fluid_totals, tiered_fluid_cost_report, tiered_fluid_phase_check, tiered_fluid_quota_check, tiered_fluid_starve_check, tiered_fluid_phase_starve_check, tiered_fluid_rewind_check, tiered_fluid_lockless_defers, TIERED_FAR_CELLS,
    far_fluid_stride_enabled, set_far_fluid_stride, far_fluid_stride_deferred, far_fluid_stride_check, far_fluid_stride_tiers,
    far_fluid_stride_stepped, far_fluid_stride_skip_permille, far_fluid_stride_parity, far_fluid_stride_live, far_fluid_stride_flow, far_fluid_stride_cost, far_fluid_stride_real_ab,
    cellular_drainage_budget, drainage_cells_deferred, drainage_cells_last_tick, drainage_cells_peak,
    water_transfer_quota_flag, set_water_transfer_quota, water_transfer_quota, water_transfer_deferred_total, water_transfer_admitted_stats,
    water_quota_begin_tick, water_transfer_quota_rr_check, water_transfer_quota_live_check,
    note_water_transfer_step_us, water_transfer_step_us_p95,
    drainage_totals, drainage_settle_step, drainage_idle_steps, drainage_feed_deferred_total, drainage_legacy_deferred_total,
    set_cellular_drainage_budget, drainage_round_robin, set_drainage_round_robin,
    drainage_step_quota_flag, set_drainage_step_quota, drainage_step_cells_p95, drainage_step_us_p95, note_drainage_step_us, drainage_quota_carry_check, DRAINAGE_CELL_QUOTA,
    set_drainage_quota_system, drainage_quota_system, drainage_quota_report, drainage_system_cells, DRAINAGE_SYSTEM_CELLS, DRAINAGE_NEAR_M, drainage_quota_system_check, drainage_window_work, cellular_outer_quota_report, cellular_outer_quota_check, cellular_outer_quota_live, cellular_outer_quota_deferred_tick, cellular_outer_inner_bypass, cellular_outer_inner_budget_bypass, cellular_outer_budget_refunds, set_cellular_outer_quota, CELLULAR_OUTER_CELLS,
    granular_slope_skip_enabled, granular_slope_skips, probe_deep_water_pressure_head,
    reset_fast_pressure_head_counters, set_fast_pressure_head, set_granular_cell_quota,
    set_granular_slope_skip, DeepWaterPressureProbe, probe_cellular_far_ab, CellularFarAbProbe,
    probe_granular_slope_skip, reset_granular_slope_skips, GranularSlopeSkipProbe,
};
pub use thermal::{
    ambient_ice_sweep, probe_ambient_ice_sweep, probe_ambient_ice_sweep_game_box, set_ambient_ice_sweep, probe_cold_air_shed_ice_melt, probe_cold_air_shed_ice_melt_well, probe_wet_melt_ramp_ice_melt, probe_wet_melt_ramp_ice_melt_windy, probe_wet_melt_ramp_ice_melt_rainy, probe_ice_corner_boost, probe_ice_corner_boost_five_face,probe_condensation_ice_melt, probe_condensation_ice_melt_roofed, probe_condensation_ice_melt_subzero, probe_condensation_non_ice, ice_condensation_gain_c, set_ice_condensation_melt, ice_condensation_melt_enabled, ice_condensation_faces,
    melt_front_enrol, probe_edited_ice_melt, probe_edited_ice_melt_at, probe_edited_ice_melt_indoor, probe_edited_ice_melt_cloud, probe_edited_ice_melt_season, probe_meltwater_ice_melt, probe_meltwater_scaled_ice_melt, probe_natural_convection_ice_melt, probe_warm_ice_melt, probe_warm_ice_melt_air, probe_warm_ice_melt_air_roofed, probe_warm_ice_melt_air_cave, probe_wind_convection_ice_melt, probe_wind_convection_ice_melt_cave, probe_wind_convection_ice_melt_roofed,set_melt_front_enrol, set_warm_ice_edit_enrol,
    set_thermal_phase_priority, thermal_phase_priority, thermal_phase_priority_cells_last_tick, thermal_phase_priority_reserve_saved, thermal_phase_priority_skips_bypassed, thermal_phase_priority_catchup_steps,
    warm_ice_counters, warm_ice_edit_enrol, WarmIceMeltProbe, probe_shaded_ice_wake, probe_shaded_overhang_ice_wake, probe_shaded_floor_block_ice_wake, shaded_ice_woken,
};
pub use thermal::{
    freeze_stats, probe_cold_water_freeze, probe_cold_water_pond_freeze, ColdPondFreezeProbe, ColdWaterFreezeProbe,
    FreezeStats, melting_ice_kept_awake,
};
pub use thermal::{
    cool_gas_skip_enabled, cool_gas_skips, probe_thermal_idle_stagger, probe_thermal_quota, probe_block_light_melt, probe_warm_substrate_melt, probe_warm_substrate_melt_on, probe_warm_substrate_melt_at,
    reset_thermal_idle_stagger_skips, set_cool_gas_skip, set_thermal_cell_quota,
    set_thermal_idle_stagger, thermal_cell_quota, thermal_cells_deferred, thermal_cells_last_tick,
    thermal_idle_stagger_enabled, thermal_idle_stagger_skips, ThermalIdleStaggerProbe,
    thermal_near_priority_counters, thermal_step_p95_index_check, thermal_step_us, thermal_step_us_p95,
    set_thermal_step_quota, thermal_step_quota, effective_thermal_cell_quota, THERMAL_STEP_QUOTA_CELLS,
    set_thermal_step_quota_cells, thermal_step_quota_cells, parse_thermal_step_quota_arg,
    thermal_step_quota_sphere_check, thermal_near_priority_last_tick, thermal_near_tick_roll_check, thermal_near_last_tick_within_quota,
    thermal_far_window_len, thermal_far_window_check, thermal_far_window_near_budget, thermal_far_window_budget_check,
    probe_cool_gas_skip, reset_cool_gas_skips, CoolGasSkipProbe,
};
pub mod water_entities;
mod world;
mod tool_source;
pub(crate) use tool_source::review_backlog;
pub use world::{apply_low_power, low_power_enabled, low_power_prior};
pub use world::{set_counted_debt, counted_debt_enabled, water_per_tick_quota_report, water_per_tick_quota_keys};
pub use world::{set_tick_clocked_edits, tick_clocked_edit_report, tick_clocked_edits};
pub use world::{cellular_far_skip, probe_cellular_far_rule, reset_cellular_far_skips};
pub use world::{set_cellular_far_half, cellular_far_half_enabled, cellular_far_skips, set_far_half_rate,far_half_rate_enabled, far_chunk_skips,set_thermal_far_half_rate, thermal_far_half_rate_enabled, thermal_far_skips,set_cellular_catch_up_cap, cellular_catch_up_cap, set_near_lane_eighths, near_lane_eighths, set_near_radius_m, near_radius_m, NEAR_SERVED, FAIR_SERVED, catch_up_deferred, set_water_cell_quota, water_cell_quota, WorldSimulation, WorkCounters, DEBUG_UNIT_BUDGET, FRONT_IDLE, FRONT_LANE, FRONT_SERVED};
pub(crate) use world::discover;

/// True when the window frame loop may cut a frame's grouped fixed steps at its wall-clock
/// gameplay deadline. Off under counted residency and under world system `fixed_step_sim_quota`
/// (default off), where every grouped step gets the same counted quota and no shared deadline.
pub(crate) fn frame_steps_wall_split(world: &crate::world::World) -> bool {
    !residency::tick_clocked(world) && !world.rules.systems.enabled("fixed_step_sim_quota")
}

/// True when a later tick can change the cell at `p`: a fluid, grain, rigid
/// core, edited construction, thermal cell or sandbox cell. Every other block is inert until an edit
/// touches it, so the scheduler does not wake it. Waking inert neighbours of
/// each edit filled the queue with stone and air that never step.
pub(crate) fn acts(world: &crate::world::World, p: glam::IVec3) -> bool {
    use crate::world::BlockId as B;
    let block = world.get(p);
    matches!(block, B::Water | B::Sand | B::Gravel | B::Ash | B::Fallout | B::RigidCore)
        || rigid::fragment_material(block)
        || thermal::active(block)
        || world.sandbox.cells.contains_key(&sandbox::key(p))
}
pub const STEP_SECONDS: f32 = engine_core::time::PLAYER_STEP_SECONDS;
const MAX_STEPS: u32 = 16;

#[derive(Default)]
pub struct SimulationClock {
    accumulated: f64,
    deferred: u32,
}

impl SimulationClock {
    pub fn advance(&mut self, elapsed: f32, running: bool) -> u32 {
        if !running || !elapsed.is_finite() || elapsed < 0.0 {
            self.accumulated = 0.0;
            self.deferred = 0;
            return 0;
        }
        // Retry the unfinished batch before accruing more wall time during a stall.
        if self.deferred > 0 { return std::mem::take(&mut self.deferred); }
        let step = STEP_SECONDS as f64;
        self.accumulated += (elapsed as f64).min(step * MAX_STEPS as f64);
        let steps = ((self.accumulated / step).floor() as u32).min(MAX_STEPS);
        self.accumulated -= steps as f64 * step;
        steps
    }

    /// Retain the unfinished batch when authority cannot advance.
    pub fn defer_steps(&mut self, steps: u32) {
        self.deferred = self.deferred.saturating_add(steps).min(MAX_STEPS);
    }

    pub fn defer_over_budget(&mut self, steps: u32, completed: u32, deadline_reached: bool) -> usize {
        if completed == 0 || completed >= steps || !deadline_reached {
            return 0;
        }
        let remaining = steps - completed;
        self.defer_steps(remaining);
        remaining as usize
    }

    /// Time banked towards the next step. Presentation-only motion (the orbital
    /// sky) adds it to the day clock so it advances every frame, not in 1/120 s hops.
    pub fn lead_seconds(&self) -> f32 {
        self.accumulated as f32
    }

    /// Presentation seconds for one frame: the steps taken plus the change in
    /// banked lead. Tracks frame time during ordinary running and freezes when
    /// authority waits; deferred steps contribute only when they complete.
    pub fn presented_seconds(&self, lead_before: f32, steps: u32) -> f32 {
        (steps as f32 * STEP_SECONDS + self.lead_seconds() - lead_before).max(0.0)
    }
}

pub use engine_core::Budget;

#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod clock_tests {
    use super::*;

    #[test]
    fn steps_plus_lead_track_elapsed_time_every_frame() {
        // 144 Hz frames against a 120 Hz step: raw steps alternate 0 and 1, but
        // steps * STEP + lead (what the orbital sky draws) grows evenly.
        let mut clock = SimulationClock::default();
        let (frame, mut steps_total, mut previous) = (1.0_f32 / 144.0, 0_u32, 0.0_f32);
        for i in 1..=288 {
            steps_total += clock.advance(frame, true);
            let drawn = steps_total as f32 * STEP_SECONDS + clock.lead_seconds();
            assert!((drawn - i as f32 * frame).abs() < 1e-4, "frame {i}: {drawn}");
            assert!(drawn - previous > frame * 0.99, "frame {i} stalled");
            previous = drawn;
        }
    }

    #[test]
    fn presented_time_is_the_frame_time_and_zero_when_stopped() {
        let mut clock = SimulationClock::default();
        let frame = 1.0_f32 / 144.0;
        for i in 1..=288 {
            let lead = clock.lead_seconds();
            let steps = clock.advance(frame, true);
            let presented = clock.presented_seconds(lead, steps);
            assert!((presented - frame).abs() < 1e-5, "frame {i}: {presented}");
        }
        let lead = clock.lead_seconds();
        let steps = clock.advance(frame, false);
        assert_eq!(clock.presented_seconds(lead, steps), 0.0);
    }
}
