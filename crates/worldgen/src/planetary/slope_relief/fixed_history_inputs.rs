//! The original Stage reference remains unchanged. Vary only memo warmth.
use super::*;

fn reset_history_memo(world: &World, cfg: &WorldSampleConfig, dir: DVec3, primed: bool) {
    crate::planetary::HISTORY_ROCK.with(|memo| *memo.borrow_mut() = None);
    if primed {
        assert!(world.history_strata(cfg, dir).is_some(), "fixed-node memo fixture");
    }
}

fn chain_with_memo(world: &World, cfg: &WorldSampleConfig, key: Key, primed: bool) -> Stage {
    let mut actual_parent = None;
    let mut expected_parent = None;
    let mut saw_active = false;
    for (spacing, passes) in [(32.0, 8), (16.0, 7), (8.0, 8), (4.0, 5)] {
        let grid = Grid {
            n: ((CORE_M + 2.0 * PAD_M) / spacing) as usize,
            cell_m: spacing,
            min_m: [f64::from(key.x) * CORE_M - PAD_M, f64::from(key.z) * CORE_M - PAD_M],
        };
        // The final border point is not jittered by Mesh::with_alignment.
        // The reference calls history_strata here; the candidate omits it.
        let last = grid.len() - 1;
        assert!(grid.on_border(last));
        let point = grid.at(last);
        let dir = Projection::Tangent.to_sphere(Face::ALL[key.face as usize],
            point[0] / atlas::HALF_M, point[1] / atlas::HALF_M);
        let mut audit = StageAudit::default();
        reset_history_memo(world, cfg, dir, primed);
        let expected = Stage::solve_reference(world, cfg, key, spacing, passes,
            expected_parent.as_ref(), false, &mut audit);
        reset_history_memo(world, cfg, dir, primed);
        let actual = Stage::solve(world, cfg, key, spacing, passes,
            actual_parent.as_ref(), false);
        same_stage(&actual, &expected);
        assert!(audit.fixed > 0, "must omit at least one real historical input");
        assert_eq!(audit.historical_some, grid.len());
        assert_eq!(audit.historical_none, 0);
        saw_active |= audit.active > 0;
        eprintln!("[fixed-history-inputs-exact] version={} seed={} primed={primed} spacing={spacing} fixed={} active={}",
            cfg.generator_version, cfg.seed, audit.fixed, audit.active);
        actual_parent = Some(actual);
        expected_parent = Some(expected);
    }
    assert!(saw_active, "fixture must also exercise retained historical inputs");
    actual_parent.unwrap()
}

#[test]
#[ignore = "actual-world fixed-node input equivalence; isolated historical version/seed"]
fn fixed_history_inputs_match_frozen_stage_with_empty_and_primed_memo() {
    let cfg = config();
    assert!(crate::planetary::geological_history(cfg.generator_version),
        "choose AXIOM_FINE_VERSION=280,283,286,287");
    let world = crate::planetary::build(&cfg, &geo::Progress::default(), true);
    let key = exposed_key(&world, &cfg);
    let cold = chain_with_memo(&world, &cfg, key, false);
    let primed = chain_with_memo(&world, &cfg, key, true);
    same_stage(&cold, &primed);
    crate::planetary::HISTORY_ROCK.with(|memo| *memo.borrow_mut() = None);
}
