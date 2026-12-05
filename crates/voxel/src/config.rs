use engine_core::VoxelScalePreset;

/// One far-region detail step (rows of `assets/far_regions.ron`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct FarStep {
    pub step: u8,
    pub min_chunk_dist: u32,
    pub stride_log2: u8,
}

/// Far-region detail steps, ordered by increasing distance.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Deserialize)]
pub struct FarRegionTable {
    pub steps: Vec<FarStep>,
    /// Opt-in low-spec steps that coarsen earlier. Empty means `steps`.
    #[serde(default)]
    pub low_spec: Vec<FarStep>,
    /// Chunks of slack the low-spec table keeps for the current step (at least 2).
    #[serde(default)]
    pub low_spec_hysteresis: u32,
}

impl FarRegionTable {
    /// The step rows in use: the low-spec block when asked for and present.
    pub fn active_steps(&self, low_spec: bool) -> &[FarStep] {
        if low_spec && !self.low_spec.is_empty() { &self.low_spec } else { &self.steps }
    }

    /// Hysteresis for the low-spec table, never below 2 chunks.
    pub fn low_spec_hysteresis(&self) -> u32 {
        self.low_spec_hysteresis.max(2)
    }

    /// Highest step whose distance is reached, with `hysteresis` chunks of
    /// slack kept for the `current` step. Returns 0 when none applies.
    pub fn step_for_distance(&self, dist: u32, current: u8, hysteresis: u32) -> u8 {
        self.step_for_distance_in(false, dist, current, hysteresis)
    }

    /// `step_for_distance` over `active_steps(low_spec)`.
    pub fn step_for_distance_in(&self, low_spec: bool, dist: u32, current: u8, hysteresis: u32) -> u8 {
        let mut best = 0;
        for s in self.active_steps(low_spec) {
            let slack = if s.step <= current { hysteresis } else { 0 };
            if dist.saturating_add(slack) >= s.min_chunk_dist && s.step > best {
                best = s.step;
            }
        }
        best
    }
}

/// First shared default for Hills, Ridged and Planet.
/// Dormant gate for the deep buried vault site (swarm range 600-699).
pub const BURIED_VAULT_GENERATOR: u32 = 690;
pub const SHARED_SURFACE_GENERATOR: u32 = 321;
/// Shared regional civilization and Anchor outskirts.
pub const REGIONAL_CIVILIZATION_GENERATOR: u32 = 322;
/// One source of truth for planet settings: hell-gate chambers read the
/// Planet's own column and the deep-time history applies the planet dials as
/// the playable climate does.
pub const SETTINGS_TRUTH_GENERATOR: u32 = 324;
/// Continuous palm fronds with a distinct foliage material.
pub const PALM_FRONDS_GENERATOR: u32 = 329;
/// Taller palms and figs with varied crown silhouettes.
pub const PALM_SPECIES_GENERATOR: u32 = 330;
/// Fixed metre and sub-metre surface bands, filtered at each voxel/LOD footprint.
pub const MULTISCALE_SURFACE_GENERATOR: u32 = 332;
/// Irregular tree crowns, fine tapered twigs and occasional bare trees.
pub const FINE_TREE_BRANCHES_GENERATOR: u32 = 333;
/// Planet rivers follow valleys in the reconstructed terrain.
pub const PLANET_VALLEY_ROUTING_GENERATOR: u32 = 334;
/// Leafless trees grow their own tapered, forked crowns.
pub const FORKED_BARE_TREES_GENERATOR: u32 = 335;
/// Habitat-driven woods and reach-specific river morphology.
pub const WATERSHED_HABITATS_GENERATOR: u32 = 336;
/// The watershed terrain with a wider atmospheric elevator network on Planet.
pub const PLANET_CORRIDOR_SPACING_GENERATOR: u32 = 337;
/// Planet rivers use local channel stages and graded valley shoulders.
pub const PLANET_GRADED_RIVERS_GENERATOR: u32 = 338;
/// Bound the river's longitudinal grade between shared junctions.
pub const PLANET_SMOOTH_RIVERS_GENERATOR: u32 = 339;
/// Preserve resistant rock contacts in canyon walls.
pub const PLANET_STRATIFIED_CANYONS_GENERATOR: u32 = 340;
/// Low-gradient rivers bend across the available valley floor.
pub const PLANET_MEANDERING_RIVERS_GENERATOR: u32 = 341;
/// River bends follow the traced low ground between drainage junctions.
pub const PLANET_VALLEY_CHANNELS_GENERATOR: u32 = 342;
/// Inland rivers alternate pools and riffles with graded, asymmetric banks.
pub const PLANET_ERODED_BANKS_GENERATOR: u32 = 343;
/// Gravel shoals build out into the inside of inland river bends.
pub const PLANET_RIVER_SHOALS_GENERATOR: u32 = 344;
/// Weathered river banks grade into the hillside and collect talus below rock cuts.
pub const PLANET_WEATHERED_BANKS_GENERATOR: u32 = 345;
/// Bake local floodplain evolution and shallow gravel fords on suitable reaches.
pub const PLANET_MOBILE_CHANNELS_GENERATOR: u32 = 346;
/// Emergent braid bars and closer, terrain-specific Survival forage.
pub const PLANET_EMERGENT_BARS_GENERATOR: u32 = 348;
/// Seeded orrery complexes on the continuous Planet terrain.
pub const PLANET_ASTRAL_DUNGEONS_GENERATOR: u32 = 351;
/// Surveyed riverside trails and passable gravel benches.
pub const PLANET_RIVERSIDE_TRAILS_GENERATOR: u32 = 353;
/// Fine-scale homes and public spaces inside surveyed villages.
pub const LIVED_IN_VILLAGES_GENERATOR: u32 = 354;
/// Connected bank routes with surveyed fords and natural discovery spurs.
pub const PLANET_WATERSHED_WALKS_GENERATOR: u32 = 355;
/// Dormant: walled street-grid towns and cities beside the surveyed villages.
pub const CITY_DISTRICTS_GENERATOR: u32 = 356;
/// Dormant: Anchor city suburbs with street blocks, lived-in house rows, shopfronts and allotments.
pub const ANCHOR_SUBURBS_GENERATOR: u32 = 357;
/// Terrain-following tree roots and faceted crowns; opt-in until native scene review.
pub const ROOTED_VEGETATION_GENERATOR: u32 = 402;
/// Integrated latest: every live 354/355 feature plus the dormant gates 356-699
/// (cities, suburbs, rooted vegetation, weighted deposits, biome variants and
/// their flora, metre flora, dungeon item gate). Exact-match gates list it
/// explicitly. Default for new Hills, Ridged and Planet worlds since 2026-11-18.
pub const INTEGRATED_GENERATOR: u32 = 700;
/// Generator 700 plus full broadleaf crowns: lower forks, larger round leaf
/// masses and a filled crown core instead of flat pads on bare S-trunks.
/// Every 700 exact-match feature also applies here.
pub const FULL_CROWNS_GENERATOR: u32 = 701;
/// Generator 701 plus the settlement road web: holds also link to the cells
/// east and north (`civilization::web`). Default for new worlds since 2026-11-18.
pub const ROAD_WEB_GENERATOR: u32 = 702;
/// Generator 702 plus vine curtains: below one-metre voxels a tree vine hangs
/// as a metre-wide curtain with a ragged hem instead of a single voxel column.
/// Dormant until reviewed in game.
pub const VINE_CURTAIN_GENERATOR: u32 = 703;
/// Opt-in: the integrated line plus the player-scale terrain family that
/// used exact-match chains on generator 290 terrain (293 ravines, fissures
/// and sinkholes, 295 knolls and dells, 297 rifts, 298 dikes, 300 gullies
/// and rills, 304 rock benches). Dormant until lab and native A/B review.
pub const PLAYER_SCALE_FORMS_GENERATOR: u32 = 710;
pub const fn uses_player_scale_forms(generator: u32) -> bool { generator == PLAYER_SCALE_FORMS_GENERATOR || generator >= PLANET_RELIEF_GENERATOR }
/// Generator 702 plus a shorter default deep-time history
/// (`INTEGRATED_HISTORY_MYR` instead of `FULL_HISTORY_MYR`) when the planet
/// recipe does not choose one. Vine curtains (703) stay off. Dormant: the lab
/// sweep (2026-11-18) saved only ~20-30 s of solve, and the shorter history is
/// a different planet (unbroken supercontinent, far more cliffs), so it waits
/// for native A/B review before it becomes the default.
pub const SHORT_HISTORY_GENERATOR: u32 = 704;
/// Opt-in: generator 704 plus rivers seated in the walked ground. Water
/// stages are lowered below the composed banks along every routed reach, each
/// river head grows out of a dry draw one link upstream instead of starting
/// at full section, and channels are cut to a deeper bankfull bed. Dormant
/// until lab and native A/B review.
pub const SEATED_RIVERS_GENERATOR: u32 = 711;
pub const fn uses_seated_rivers(generator: u32) -> bool { generator == SEATED_RIVERS_GENERATOR }
/// Opt-in: generator 702 plus pedogenic soil profiles (`assets/soils.ron`,
/// `engine_worldgen::soil`) in planet soil bands and soil fertility in crop
/// growth. Dormant until native A/B review.
pub const SOIL_PROFILES_GENERATOR: u32 = 715;
pub const fn uses_soil_profiles(generator: u32) -> bool { generator == SOIL_PROFILES_GENERATOR }
/// Opt-in: generator 702 plus visible tree boles (`engine_worldgen::trees::uses_trunk_forms`):
/// no trunk in a trail corridor, wood beats a neighbour's leaves, crowns lifted
/// to a per-species clear bole with a root flare. Shares 700's planet solve.
pub const TRUNK_FORMS_GENERATOR: u32 = 713;
/// Opt-in: generator 702 plus slender conifer wood. The stem tapers to a
/// point inside the leader, bough wood thins with height and stops in the
/// lower half of the crown, so the upper crown is needles instead of log
/// crosses. Needle pads are unchanged. Dormant until native A/B review.
pub const SLENDER_CONIFERS_GENERATOR: u32 = 716;
pub const fn uses_slender_conifers(generator: u32) -> bool { generator == SLENDER_CONIFERS_GENERATOR }
/// Gate 716 also hangs coconut clusters under Royal and Feather palm crowns.
pub const fn uses_palm_coconuts(generator: u32) -> bool { generator == SLENDER_CONIFERS_GENERATOR }
/// Generator 702 plus true mirrored octahedron hedron crystals. The solid root
/// column that joined the cut to the pedestal is gone, so the lower tip rests
/// on the socket. `>=`: a pure feature of the hedron site, independent of the
/// terrain line. Keeps every 700-702 feature and shares 700's planet solve.
/// Default for new Hills, Ridged and Planet worlds since 2026-11-28.
pub const TRUE_OCTAHEDRON_GENERATOR: u32 = 730;
pub const fn uses_true_octahedron(generator: u32) -> bool { generator >= TRUE_OCTAHEDRON_GENERATOR }
/// Generator 730 plus structural relief on Hills and Ridged ground
/// (`engine_worldgen::geo::drylands`, `geo::strata`): dipping beds that set the
/// bedrock, benches and cliffs where resistant beds cross a rock slope, gullies
/// and rills, vegetated sandhill dunes and badland hoodoos. `>=`: it composes
/// with every later release. Planet worlds are unchanged and share 700's solve.
/// Default for new Hills, Ridged and Planet worlds since 2026-11-29.
pub const STRUCTURAL_RELIEF_GENERATOR: u32 = 731;
pub const fn uses_structural_relief(generator: u32) -> bool { generator >= STRUCTURAL_RELIEF_GENERATOR }
/// Gate 732: a planet cave under saturated ground has no air strip. Where the
/// aquifer stands above the 7 m cover of a column, the passage is left
/// uncarved down to that cover, so cave water never takes the shape of the
/// hillside above it. `>=`.
pub const SEALED_CAVE_WATER_GENERATOR: u32 = 732;
pub const fn uses_sealed_cave_water(generator: u32) -> bool { generator >= SEALED_CAVE_WATER_GENERATOR }
/// Gate 733: a dungeon loop passage that crosses a lock is a Barred Door in
/// place of a tombstone plug. It opens, without a key, from the side that lies
/// behind every lock the other side needs, so each locked wing ends in a
/// one-way shortcut back toward the hub. `>=`: a pure feature of the complex.
pub const DUNGEON_SHORTCUTS_GENERATOR: u32 = 733;
pub const fn uses_dungeon_shortcuts(generator: u32) -> bool { generator >= DUNGEON_SHORTCUTS_GENERATOR }
/// Gate 734: Planet worlds take the player-scale family of gate 710 by default
/// (`uses_player_scale_forms`): 293 ravines, fissures and sinkholes, 295 knolls
/// and dells, 297 rifts, 298 dikes, 300 gullies, rills and terracettes, 304 rock
/// benches from the solved beds. It changes the solved ground, so it is left
/// out of `planetary::terrain_generator` and solves its own planet. `>=`.
/// Hills and Ridged are unchanged. Default for new worlds since 2026-11-29.
pub const PLANET_RELIEF_GENERATOR: u32 = 734;
/// Gate 735: dungeon complexes lay their rooms along a spine. The room tree is
/// a depth-first walk from the reveal hall instead of a weighted spanning tree,
/// so the Core lies deep and the critical path is long enough for locks (before
/// it 38% of complexes ran entry, one room, Core, with no edge left for a small
/// lock). Keys may also wait in flooded or breached rooms, as the magnetic
/// boots already could. `>=`: a pure feature of the complex.
pub const DUNGEON_SPINE_GENERATOR: u32 = 735;
pub const fn uses_dungeon_spine(generator: u32) -> bool { generator >= DUNGEON_SPINE_GENERATOR }
/// Gate 736: Planet mountain belts carry tilted strata (`engine_worldgen`
/// `planetary::tilted`, `geo::strata`). A seeded fold lifts the beds by up to a
/// few hundred metres (typical dip 25 degrees), so collision ranges get dipping
/// cliffs and benches and banded limestone, stone and sandstone that follow
/// them, instead of contour benches on level beds. Visible cover and voxel rock
/// only: it shares generator 734's solve. `>=`. Hills and Ridged are unchanged.
/// Default for new worlds since 2026-11-30.
pub const TILTED_STRATA_GENERATOR: u32 = 736;
pub const fn uses_tilted_strata(generator: u32) -> bool { generator >= TILTED_STRATA_GENERATOR }
/// Gate 737: buried history (`engine_worldgen::burial`, spec
/// `docs/superpowers/specs/2026-11-30-buried-history-design.md`, slice H2).
/// The old storehouse under each Planet hold lies under the cover that the
/// region's recorded landslides, debris flows, rockfalls, avalanches and
/// floods laid since it was abandoned: deep in valleys and fans, roofless at
/// the surface where the ground has eroded, with the deposits stacked above
/// it in order. Holds only; it shares generator 734's solve. `>=`.
pub const BURIED_HISTORY_GENERATOR: u32 = 737;
pub const fn uses_buried_history(generator: u32) -> bool { generator >= BURIED_HISTORY_GENERATOR }
/// Gate 738: Planet soil cover thins with slope (full below tan 0.47, gone at
/// tan 0.84, a seeded 4 m jitter of about 3 degrees), so steep ground shows the
/// tilted beds instead of one dark skin. Cover only; shares 734's solve. `>=`
/// (also implies 737). Dormant: not `CURRENT_GENERATOR_VERSION`.
pub const PLANET_BARE_SLOPE_GENERATOR: u32 = 738;
pub const fn uses_bare_slopes(generator: u32) -> bool { generator >= PLANET_BARE_SLOPE_GENERATOR }
/// Gate 739: Planet ridge crests that are convex on a 4 m stencil and carry
/// under 0.5 m of cover lose it and stand 0-3 m of bed rock proud, in steps of
/// the local bed thickness chosen per 8 m cell by a seeded hash. Visible ground
/// only; shares 734's solve. `>=` (implies 738). Dormant: not
/// `CURRENT_GENERATOR_VERSION`.
pub const CREST_OUTCROPS_GENERATOR: u32 = 739;
pub const fn uses_crest_outcrops(generator: u32) -> bool { generator >= CREST_OUTCROPS_GENERATOR }
/// Gate 740: formations thicker than 6 m carry 0.5-1.5 m interbeds every 3-8 m
/// of stratigraphic height, chosen by a seeded hash and made of an adjacent
/// formation's rock, so cliffs and risers show more than one bed. On fine
/// footprints (<= 2 m) with slope tan >= 0.35 an interbed at the surface also
/// lifts ground to its top contact (riser <= 1.5 m), cutting ledges into
/// tilted hillsides. Shares 734's solve. `>=` (implies 739). Dormant: not
/// `CURRENT_GENERATOR_VERSION`.
pub const THIN_INTERBEDS_GENERATOR: u32 = 740;
pub const fn uses_thin_interbeds(generator: u32) -> bool { generator >= THIN_INTERBEDS_GENERATOR }
pub const CURRENT_GENERATOR_VERSION: u32 = TILTED_STRATA_GENERATOR;

/// Generator 700 or a later integrated release that keeps all of its features.
pub const fn is_integrated(generator: u32) -> bool {
    matches!(generator, INTEGRATED_GENERATOR | FULL_CROWNS_GENERATOR | ROAD_WEB_GENERATOR | VINE_CURTAIN_GENERATOR
        | SHORT_HISTORY_GENERATOR | PLAYER_SCALE_FORMS_GENERATOR | SEATED_RIVERS_GENERATOR | SOIL_PROFILES_GENERATOR
        | TRUNK_FORMS_GENERATOR | SLENDER_CONIFERS_GENERATOR | TRUE_OCTAHEDRON_GENERATOR | STRUCTURAL_RELIEF_GENERATOR
        | SEALED_CAVE_WATER_GENERATOR | DUNGEON_SHORTCUTS_GENERATOR | PLANET_RELIEF_GENERATOR
        | DUNGEON_SPINE_GENERATOR | TILTED_STRATA_GENERATOR | BURIED_HISTORY_GENERATOR | PLANET_BARE_SLOPE_GENERATOR
        | CREST_OUTCROPS_GENERATOR | THIN_INTERBEDS_GENERATOR)
}

/// Default deep-time history length of the short-history line (704, 711), in Myr.
pub const INTEGRATED_HISTORY_MYR: u16 = 240;

/// Simulated history length a generator uses when the planet recipe does not
/// choose one. Listed, not `>=`: 710 forks from 703 and keeps the full
/// history; every other deep-time generator runs the full 720 Myr.
pub const fn default_history_myr(generator: u32) -> u16 {
    if matches!(generator, SHORT_HISTORY_GENERATOR | SEATED_RIVERS_GENERATOR) { INTEGRATED_HISTORY_MYR }
    else { crate::FULL_HISTORY_MYR }
}

/// Metre-wide vine curtains at sub-metre voxels (gate 703). Listed, not `>=`:
/// 704 keeps them off while they wait for review; 710 inherited them.
pub const fn uses_vine_curtains(generator: u32) -> bool {
    matches!(generator, VINE_CURTAIN_GENERATOR | PLAYER_SCALE_FORMS_GENERATOR)
}

/// Full broadleaf crowns (gate 701).
pub const fn uses_full_crowns(generator: u32) -> bool {
    generator >= FULL_CROWNS_GENERATOR
}

pub const fn uses_watershed_habitats(generator: u32) -> bool {
    matches!(generator, WATERSHED_HABITATS_GENERATOR..=PLANET_MOBILE_CHANNELS_GENERATOR
        | PLANET_EMERGENT_BARS_GENERATOR | PLANET_ASTRAL_DUNGEONS_GENERATOR
        | PLANET_RIVERSIDE_TRAILS_GENERATOR | LIVED_IN_VILLAGES_GENERATOR | PLANET_WATERSHED_WALKS_GENERATOR
        | ROOTED_VEGETATION_GENERATOR) || is_integrated(generator)
}

pub const fn uses_planet_footpaths(generator: u32) -> bool {
    matches!(generator, PLANET_RIVERSIDE_TRAILS_GENERATOR | PLANET_WATERSHED_WALKS_GENERATOR) || is_integrated(generator)
}

/// Connected bank routes and fords (gate 355) rather than gate 353's riverside trails.
pub const fn uses_watershed_walks(generator: u32) -> bool {
    generator == PLANET_WATERSHED_WALKS_GENERATOR || is_integrated(generator)
}

/// Terrain-following roots and faceted crowns (gate 402).
pub const fn uses_rooted_vegetation(generator: u32) -> bool {
    generator == ROOTED_VEGETATION_GENERATOR || is_integrated(generator)
}

/// Planet deposit weights choose ore body families (gate 646).
pub const fn uses_weighted_deposits(generator: u32) -> bool {
    generator == WEIGHTED_DEPOSIT_GENERATOR || is_integrated(generator)
}

pub const fn uses_planet_valley_routing(generator: u32) -> bool {
    matches!(generator, PLANET_VALLEY_ROUTING_GENERATOR | FORKED_BARE_TREES_GENERATOR)
        || uses_watershed_habitats(generator)
}
/// Sculpted Highfold and Gloaming terrain for newly generated realms.
pub const REALM_LANDSCAPES_GENERATOR: u32 = 325;
/// Landmark islands and varied Gloaming groves.
pub const REALM_LANDMARKS_GENERATOR: u32 = 328;
/// Reference-led realm ridges, wet hollows and branching island crowns.
pub const REALM_ECOLOGY_GENERATOR: u32 = 347;
/// Broad archipelagos and vertically layered Hell vaults.
pub const REALM_ARCHIPELAGO_GENERATOR: u32 = 349;
pub const HELL_VERTICAL_GENERATOR: u32 = 350;
/// Monumental arcades, terraced infernal palaces and weathered realm courts.
pub const ROMANTIC_REALMS_GENERATOR: u32 = 352;
pub const fn is_realm_landmark_generator(version: u32) -> bool {
    matches!(version, REALM_LANDMARKS_GENERATOR | REALM_ECOLOGY_GENERATOR | REALM_ARCHIPELAGO_GENERATOR | ROMANTIC_REALMS_GENERATOR)
}

pub const fn is_realm_landscape_generator(version: u32) -> bool {
    matches!(version, REALM_LANDSCAPES_GENERATOR | REALM_LANDMARKS_GENERATOR | REALM_ECOLOGY_GENERATOR | REALM_ARCHIPELAGO_GENERATOR | ROMANTIC_REALMS_GENERATOR)
}
/// The starter workshop has a flooded supply gallery off its mine decline.
pub const WORKSHOP_SUPPLY_GENERATOR: u32 = 241;
/// Regional landmarks follow their habitats and farmhouses cluster in villages.
pub const CURATED_SURFACE_GENERATOR: u32 = 240;
/// Primary and weathered ore minerals share the established refining chains.
pub const ORE_MINERAL_GENERATOR: u32 = 235;
/// Dormant: a planet's deposit weights choose one ore body family per 48 m
/// cell. Zero weights keep the generator 235 deposits.
pub const WEIGHTED_DEPOSIT_GENERATOR: u32 = 646;
/// Dormant: sub-biome variants from `assets/biomes.ron` chosen per 64 m cell
/// inside the winning family. Earlier generators keep the plain families.
pub const BIOME_VARIANTS_GENERATOR: u32 = 647;
/// Dormant: each sub-biome's `plants` and `surface` rows from `assets/biomes.ron`
/// decorate its cells. Earlier generators keep the family flora and soil.
pub const BIOME_VARIANT_FLORA_GENERATOR: u32 = 697;
/// Dormant: ground plants keep their metre size at sub-metre voxels in every
/// world type. Earlier generators grow one-cell plants outside gate-295 planets.
pub const METRE_FLORA_GENERATOR: u32 = 698;
/// Dormant: each live settlement of 8+ households gets a stone watchtower
/// beside its own road, 70 m along it. Earlier generators build none.
pub const WATCHTOWER_GENERATOR: u32 = 640;
/// Connected ruin routes, grounded vegetation and purposeful salvage.
pub const ANCHOR_EXPLORATION_GENERATOR: u32 = 229;
/// Wild flora pack: water, shore, wild crop, desert, small tree and cave plants.
pub const WILD_FLORA_GENERATOR: u32 = 210;
/// Branch-attached foliage shaped by the tree's growth habit.
pub const DISTINCT_FOLIAGE_GENERATOR: u32 = 207;
/// Broad woodland crowns, shrub colonies and larger ground plants.
pub const CANOPY_UNDERSTORY_GENERATOR: u32 = 194;
/// Larger Anchor cities with zoned blocks and building-specific salvage.
pub const ANCHOR_CITY_GENERATOR: u32 = 190;
/// Anchor landmarks, street-level exploration routes and damaged skylines.
pub const ANCHOR_RUIN_ROUTE_GENERATOR: u32 = 200;
/// Terrain-following Anchor wards and street-connected transit landmarks.
pub const ANCHOR_TERRACE_GENERATOR: u32 = 216;
/// New aspen, cypress and acacia forms in their native habitats.
pub const WOODLAND_VARIETY_GENERATOR: u32 = 185;
/// Species-specific branching and crowns for large woodland trees.
pub const TREE_MORPHOLOGY_GENERATOR: u32 = 182;
/// Larger biome-specific forest canopies and old-growth trees.
pub const TALL_WOODLAND_GENERATOR: u32 = 180;
/// Localized bamboo groves and climate-weighted ground flora.
pub const SURFACE_FLORA_GENERATOR: u32 = 177;
/// Connected Anchor districts and rebuilt ruin architecture.
pub const REBUILT_RUINS_GENERATOR: u32 = 179;
/// Palms and figs, reachable canopy vines and shallow rainforest swales.
pub const RAINFOREST_FLOOR_GENERATOR: u32 = 169;
/// Fallen rainforest trunks in canopy gaps and on stable forest floors.
pub const RAINFOREST_DEADWOOD_GENERATOR: u32 = 168;
/// Amazonian rainforest canopy with distinct tall and wide emergent trees.
pub const AMAZONIAN_CANOPY_GENERATOR: u32 = 167;
/// Rainforest stand openings, fern colonies and leaf litter.
pub const RAINFOREST_UNDERSTORY_GENERATOR: u32 = 166;
/// Taller rainforest canopy and broad-crowned emergent trees.
pub const TALL_RAINFOREST_GENERATOR: u32 = 165;
/// Layered rainforest canopies and clustered undergrowth in new worlds.
pub const RAINFOREST_GENERATOR: u32 = 162;
pub const HILLS_CANE_GENERATOR: u32 = 149;
/// Adds the editable spillway beside Fernwake's orchard.
pub const FERNWAKE_SPILLWAY_GENERATOR: u32 = 153;
/// River valleys retain their physical relief in distant Planet sampling.
pub const WATERSHED_LOD_GENERATOR: u32 = 145;
/// Tree-only release of the leaf relief and branch-attached crown work.
/// Keep their original gates for previously authored higher-version worlds.
pub const TREE_DETAIL_GENERATOR: u32 = 127;
/// Recovered biome families, regional roads and abandoned districts.
pub const RECOVERED_SYSTEMS_GENERATOR: u32 = 144;
/// New customized planets share the standard Planet terrain pipeline.
/// CUSTOM_PLANET_VERSION (136) remains the minimum recipe format and legacy gate.
pub const CUSTOM_PLANET_GENERATOR_VERSION: u32 = PLANET_GENERATOR_VERSION;
/// Connected spherical tectonics, climate, drainage and local terrain.
pub const SEAMLESS_PLANET_GENERATOR: u32 = 142;
/// Player-built thresholds and the red, open-sky Hell terrain. Older realms
/// retain their climate, material distribution and saved portal addresses.
pub const HELL_PORTAL_GENERATOR: u32 = 143;
/// Shelves, fungal colonies and volcanic exposure for newly linked Hell realms.
pub const HELL_ECOLOGY_GENERATOR: u32 = 146;
/// Fungal Hell with explorable camp ruins.
pub const HELL_RUINS_GENERATOR: u32 = 147;
/// Ruins surveyed for dry ground and an open approach.
pub const HELL_SURVEYED_RUINS_GENERATOR: u32 = 148;
/// Hell terrain driven by its parent planet recipe.
pub const HELL_MIRROR_GENERATOR: u32 = 150;
/// Regional Hell terrain, ecology and hazards.
pub const HELL_BIOME_GENERATOR: u32 = 159;
/// Plate-driven coasts and bathymetry for new Planet worlds.
pub const COASTAL_PLANET_GENERATOR: u32 = 151;
/// Conserved hillslope transport alongside runoff incision.
pub const TALUS_PLANET_GENERATOR: u32 = 152;
/// Sedimentary beds shape inland slopes and their exposed rock.
pub const BEDDING_PLANET_GENERATOR: u32 = 154;
/// Discharge-scaled rivers and depositional deltas on the spherical watershed.
pub const ALLUVIAL_PLANET_GENERATOR: u32 = 155;
/// Reconstructs solved land heights with shared vertex slopes.
pub const CONTINUOUS_RELIEF_PLANET_GENERATOR: u32 = 156;
/// Erodes joints into gullies and forms talus at the foot of sedimentary cliffs.
pub const SCREE_PLANET_GENERATOR: u32 = 157;
/// Seasonal soil over shallow ground ice in cold, wet sediment.
pub const PERMAFROST_PLANET_GENERATOR: u32 = 158;
/// Evolving river mouths with conservative shallow-water and sediment transport.
pub const MORPHODYNAMIC_PLANET_GENERATOR: u32 = 160;
/// Age-progressive oceanic shields and erosion of volcanic islands.
pub const HOTSPOT_PLANET_GENERATOR: u32 = 161;
/// Compose coastal erosion and deposits with the native shoreline relief.
pub const COASTAL_RELIEF_PLANET_GENERATOR: u32 = 163;
/// Collapsed summits and lava fields on active oceanic shields.
pub const VOLCANIC_LANDFORM_PLANET_GENERATOR: u32 = 164;
/// Tidal channels, point bars and floodplain benches on sediment-fed shelves.
pub const ESTUARY_PLANET_GENERATOR: u32 = 175;
/// Broader, curved approaches where the solved river meets the sea.
pub const COASTAL_APPROACH_PLANET_GENERATOR: u32 = 178;
/// Eroded composite cones, collapse scars and volcanic aprons on Planet worlds.
pub const STRATOVOLCANO_PLANET_GENERATOR: u32 = 181;
/// Time-evolved spherical crust for newly generated planets.
pub const CONTINENTAL_DRIFT_GENERATOR: u32 = 183;
/// Continuous bed elevations across the open-ocean shoreline.
pub const CONTINUOUS_COAST_PLANET_GENERATOR: u32 = 191;
/// Local runoff incision and talus on volcanic edifices.
pub const VOLCANIC_FLANK_EROSION_GENERATOR: u32 = 192;
/// Finite placer deposits in spherical river beds and low gravel benches.
pub const PLACER_PLANET_GENERATOR: u32 = 196;
/// Valley-guided rivers with pools, point bars and unequal banks.
pub const RIVER_MORPHOLOGY_GENERATOR: u32 = 217;
/// Tilted collapse blocks and nested scarps on active hotspot shields.
pub const CALDERA_FAULTS_GENERATOR: u32 = 218;
/// Tidal river mouths and suspended sediment from the coastal hydraulic solve.
pub const COASTAL_DELTA_GENERATOR: u32 = 230;
/// Inland gravel transport and bank retreat in broad alluvial valleys.
pub const MOBILE_RIVERBED_GENERATOR: u32 = 231;
/// Surveyed regional roads between Anchor district gateways.
pub const ANCHOR_ROAD_GENERATOR: u32 = 233;
/// Wider lowland floodplains, with migration and neck capture over a whole bend.
pub const FLOODPLAIN_MEANDER_GENERATOR: u32 = 234;
pub const PLANET_FREIGHT_GENERATOR: u32 = 236;
/// Floodplain relief from successive positions of the migrating bank.
pub const FLOODPLAIN_SCROLL_GENERATOR: u32 = 237;
/// Flood abrasion of exposed rock and buried coal-bearing sedimentary beds.
pub const BEDROCK_RIVER_GENERATOR: u32 = 238;
/// Terrain grading and building details around planetary freight sites.
pub const PLANET_FREIGHT_SITE_GENERATOR: u32 = 239;
/// Regional settlement history follows solved planetary terrain.
pub const CIVILIZATION_GENERATOR: u32 = 242;
/// The planetary freight site includes an independent service crossing.
pub const PLANET_FREIGHT_DETOUR_GENERATOR: u32 = 243;
/// Dormant: district viaducts aim along a line toward the braid exchange, break only at a found cause.
pub const ANCHOR_LINE_GENERATOR: u32 = 250;
/// Tectonic terrain with refined erosion and routed groundwater.
pub const WATERSHED_EROSION_GENERATOR: u32 = 272;
/// Climate strata, eruptions and fault history coupled to plate motion.
pub const GEOLOGICAL_HISTORY_GENERATOR: u32 = 280;
pub const EVOLVED_WATERSHEDS_GENERATOR: u32 = 281;
/// Separate plate, event and sediment clocks; subsiding volcanic reef platforms.
pub const RESOLVED_HISTORY_GENERATOR: u32 = 282;
/// Historical sea-level cycles and offshore-only bathymetry.
pub const CHANGING_SEAS_GENERATOR: u32 = 283;
/// Momentum-routed tributaries and continuous main-stem reaches.
pub const BRANCHING_WATERSHEDS_GENERATOR: u32 = 284;
/// Climate-driven ice history, terrain-linked woodland and connected travel routes.
pub const LANDSCAPE_CYCLES_GENERATOR: u32 = 286;
/// Extended continental and climate evolution for newly created planets.
pub const DEEP_TIME_GENERATOR: u32 = 287;
/// Deep-time history with a fractal, rock-dependent shoreline planform.
pub const FRACTAL_COAST_GENERATOR: u32 = 288;
/// Generator 288 plus wave-driven longshore shorelines and rock-grain coasts.
pub const PROCESS_COAST_GENERATOR: u32 = 289;
/// Generator 288 coasts plus clean riverbeds, ponds and sandier shores.
pub const CLEAN_RIVERBED_GENERATOR: u32 = 290;
/// Generator 290 terrain plus ravines, fissure swarms and sinkholes (opt-in).
pub const GROUND_BREAK_GENERATOR: u32 = 293;
/// Generator 290 terrain plus fine relief, shore forms, climate plants and plant stamps (opt-in).
pub const LIVING_SURFACE_GENERATOR: u32 = 295;
/// Generator 290 terrain plus lowland rivers that sit in their plain: levees, backswamps, marsh (opt-in).
pub const LOWLAND_RIVER_GENERATOR: u32 = 296;
/// Generator 290 terrain plus faulted rift valleys, the 293 ground breaks and the 295 living surface (opt-in).
pub const RIFT_VALLEY_GENERATOR: u32 = 297;
/// Generator 297 terrain plus basalt dikes: rift-parallel and volcano-radial swarms that cut the strata (opt-in).
pub const DIKE_SWARM_GENERATOR: u32 = 298;
/// Anchor city outskirts: lanes that fray out past the kerb and lots thinning with distance (opt-in).
pub const ANCHOR_OUTSKIRTS_GENERATOR: u32 = 299;
/// Generator 298 terrain and 296 lowland rivers plus slope-aligned gullies, rock benches and terracettes (opt-in).
pub const CARVED_SURFACE_GENERATOR: u32 = 300;
/// Dungeon tilework, false-wall caches and shared mechanical fittings.
pub const DUNGEON_MECHANISMS_GENERATOR: u32 = 310;
pub const RAINFOREST_BRANCHING_GENERATOR: u32 = 311;
/// Generator 300 terrain plus rock relief: solved bed resistance raises risers and caprock benches (opt-in).
pub const ROCK_RELIEF_GENERATOR: u32 = 304;
pub const PLANET_GENERATOR_VERSION: u32 = CURRENT_GENERATOR_VERSION;
pub const WORLD_MIN_Y_METERS: f32 = -16.0;
pub const WORLD_MAX_Y_METERS: f32 = 512.0;
pub const WATER_LEVEL_METERS: f32 = 12.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Deserialize)]
pub enum WorldType {
    Superflat,
    /// Legacy surface terrain retained for existing saves and generation reviews.
    Hills,
    /// Legacy highlands retained for existing saves and generation reviews.
    Ridged,
    /// A planet's region in the shared Nether dimension; seed is the parent planet seed.
    Nether,
    Planet,
    /// Maze shell. New worlds start on the expedition; older generators keep their shape.
    Manyfold,
    /// Hanging precinct. Charted arches leave for the Nether and the Manyfold.
    Hall,
    /// A pocket dimension entered through a placed gate; the kind picks its
    /// generator. Save code 7 + kind index. No historical world is a realm, so
    /// the first realm generator needs no version gate; later changes do.
    Realm(RealmKind),
}

/// Pocket dimensions sharing one crossing and one save slot scheme.
///
/// Adding a realm (each step is one arm or one file; the compiler lists the
/// exhaustive matches that need an arm):
/// 1. A variant here, appended, with `code`, `title`, `short`, `has_sky`.
/// 2. A pure generator `engine_worldgen::<realm>` with `column`, `block`,
///    `spawn`, and its dispatch lines in `engine_worldgen::sample_column_uncached`
///    and `sample_block_in_world`. No gate is needed for a realm's first layout.
/// 3. A gate block and its arm in `app::world::lightless_gate::{gate_realm, file, arrival}`.
/// 4. Presentation: `portals::realm::realm_lighting`, motes in
///    `mesh::models::realm_air::families`, spawns via `habitat::Context::at`.
/// 5. Optional life: a module like `app::world::lightless_life` (sidecar state,
///    seeded steps, away-time replay from the day clock).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, serde::Deserialize)]
pub enum RealmKind {
    /// Lightless caverns under every world. Dense ore; the dark is lethal.
    Lightless,
    /// The Gilded Cave: palace gallery, coin cavern and pillar grotto.
    Gilded,
    /// The Highfold: islands hanging over a shallow sea, reached from high open ground.
    Highfold,
    /// The Gloaming: a dusk forest of giant trees, reached from deep woods.
    Gloaming,
    /// The moon's ground as voxels, entered by landing on it and left by climbing away.
    Moon,
    /// Orbital Ringworld megastructure: wrapped cylindrical biosphere strip with rim walls and overhead arch.
    Ringworld,
}

impl RealmKind {
    pub const ALL: [RealmKind; 6] = [
        RealmKind::Lightless,
        RealmKind::Gilded,
        RealmKind::Highfold,
        RealmKind::Gloaming,
        RealmKind::Moon,
        RealmKind::Ringworld,
    ];
    /// Save and checkpoint code; append new kinds, never reorder.
    pub const fn code(self) -> u8 {
        match self {
            RealmKind::Lightless => 7,
            RealmKind::Gilded => 8,
            RealmKind::Highfold => 9,
            RealmKind::Gloaming => 10,
            RealmKind::Moon => 11,
            RealmKind::Ringworld => 12,
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.code() == code)
    }
    /// Player-visible name, as an arrival or a map title shows it.
    pub const fn title(self) -> &'static str {
        match self {
            RealmKind::Lightless => "The Lightless",
            RealmKind::Gilded => "The Gilded Cave",
            RealmKind::Highfold => "The Highfold",
            RealmKind::Gloaming => "The Gloaming",
            RealmKind::Moon => "The Moon",
            RealmKind::Ringworld => "The Ringworld",
        }
    }
    /// One-word label for world lists.
    pub const fn short(self) -> &'static str {
        match self {
            RealmKind::Lightless => "Lightless",
            RealmKind::Gilded => "Gilded Cave",
            RealmKind::Highfold => "Highfold",
            RealmKind::Gloaming => "Gloaming",
            RealmKind::Moon => "Moon",
            RealmKind::Ringworld => "Ringworld",
        }
    }
    /// Open sky: daylight, weather-free air and surface streaming bands.
    pub const fn has_sky(self) -> bool {
        matches!(self, RealmKind::Highfold | RealmKind::Gloaming | RealmKind::Moon | RealmKind::Ringworld)
    }
}

impl WorldType {
    /// One byte shared by saves, checkpoints, cache keys and preferences.
    pub const fn code(self) -> u8 {
        match self {
            WorldType::Superflat => 0,
            WorldType::Hills => 1,
            WorldType::Ridged => 2,
            WorldType::Nether => 3,
            WorldType::Planet => 4,
            WorldType::Manyfold => 5,
            WorldType::Hall => 6,
            WorldType::Realm(kind) => kind.code(),
        }
    }
    pub fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            0 => WorldType::Superflat,
            1 => WorldType::Hills,
            2 => WorldType::Ridged,
            3 => WorldType::Nether,
            4 => WorldType::Planet,
            5 => WorldType::Manyfold,
            6 => WorldType::Hall,
            c => WorldType::Realm(RealmKind::from_code(c)?),
        })
    }
    pub fn realm(self) -> Option<RealmKind> {
        match self {
            WorldType::Realm(kind) => Some(kind),
            _ => None,
        }
    }
    /// Closed worlds with their own column generator and no sky.
    pub fn is_interior(self) -> bool {
        match self {
            WorldType::Hall => true,
            WorldType::Realm(kind) => !kind.has_sky(),
            _ => false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldSampleConfig {
    pub generator_version: u32,
    pub seed: u32,
    pub world_type: WorldType,
    pub voxel_scale: VoxelScalePreset,
    pub planet: Option<crate::PlanetSettings>,
}

impl WorldSampleConfig {
    /// Both ordinary planets and new Hell realms use the cube-sphere chart.
    pub fn is_planet(self) -> bool {
        self.world_type == WorldType::Planet
            || self.is_hell()
    }
    /// Dedicated dimension recipe. Later ordinary-world generators must not
    /// silently change the layout or identity of their historical Nether links.
    pub fn is_hell(self) -> bool {
        self.world_type == WorldType::Nether && Self::is_hell_generator(self.generator_version)
    }
    pub fn is_hell_generator(version: u32) -> bool {
        matches!(version, HELL_PORTAL_GENERATOR | HELL_ECOLOGY_GENERATOR | HELL_RUINS_GENERATOR | HELL_SURVEYED_RUINS_GENERATOR | HELL_MIRROR_GENERATOR | HELL_BIOME_GENERATOR | HELL_VERTICAL_GENERATOR | ROMANTIC_REALMS_GENERATOR)
    }
    pub fn hell_ruins(self) -> bool {
        self.world_type == WorldType::Nether && matches!(self.generator_version, HELL_RUINS_GENERATOR | HELL_SURVEYED_RUINS_GENERATOR | HELL_MIRROR_GENERATOR | HELL_BIOME_GENERATOR | HELL_VERTICAL_GENERATOR | ROMANTIC_REALMS_GENERATOR)
    }
    pub fn hell_ecology(self) -> bool {
        self.world_type == WorldType::Nether && matches!(self.generator_version, HELL_ECOLOGY_GENERATOR | HELL_RUINS_GENERATOR | HELL_SURVEYED_RUINS_GENERATOR | HELL_MIRROR_GENERATOR | HELL_BIOME_GENERATOR | HELL_VERTICAL_GENERATOR | ROMANTIC_REALMS_GENERATOR)
    }
    pub fn hell_mirror(self) -> bool {
        self.world_type == WorldType::Nether && matches!(self.generator_version, HELL_MIRROR_GENERATOR | HELL_BIOME_GENERATOR | HELL_VERTICAL_GENERATOR | ROMANTIC_REALMS_GENERATOR)
    }

    /// Whether this generator can persist a planet recipe.
    pub fn supports_planet_recipe(self) -> bool {
        self.hell_mirror() || (self.world_type == WorldType::Planet && self.generator_version >= crate::CUSTOM_PLANET_VERSION)
    }
    pub fn planet_settings(self) -> Option<crate::PlanetSettings> {
        self.supports_planet_recipe().then_some(self.planet).flatten()
    }

    pub fn planet_fingerprint(self) -> u64 {
        self.planet_settings().map_or(0, crate::PlanetSettings::fingerprint)
    }

    pub fn civilization_enabled(self) -> bool {
        self.planet_settings().is_none_or(|settings| settings.civilization == crate::CivilizationMode::Living)
    }

    pub fn voxel_meters(self) -> f32 {
        self.voxel_scale.meters()
    }

    pub fn inv_voxel_meters(self) -> f32 {
        self.voxel_meters().recip()
    }

    pub fn world_x(self, x: i32) -> f32 {
        x as f32 * self.voxel_meters()
    }

    pub fn world_y(self, y: i32) -> f32 {
        y as f32 * self.voxel_meters()
    }

    pub fn world_z(self, z: i32) -> f32 {
        z as f32 * self.voxel_meters()
    }

    pub fn blocks_for_height(self, meters: f32) -> i32 {
        (meters * self.inv_voxel_meters()).round() as i32
    }

    pub fn blocks_for_span(self, meters: f32) -> i32 {
        ((meters * self.inv_voxel_meters()).ceil() as i32).max(1)
    }

    pub fn min_world_y(self) -> i32 {
        (if self.generator_version >= 2 {
            -64.0
        } else {
            WORLD_MIN_Y_METERS
        } * self.inv_voxel_meters())
        .floor() as i32
    }

    pub fn max_world_y(self) -> i32 {
        (WORLD_MAX_Y_METERS * self.inv_voxel_meters()).ceil() as i32
    }

    pub fn water_level(self) -> i32 {
        self.blocks_for_height(WATER_LEVEL_METERS)
    }

    pub fn clamp_height(self, y: i32) -> i32 {
        y.clamp(self.min_world_y() + 4, self.max_world_y() - 3)
    }
}
