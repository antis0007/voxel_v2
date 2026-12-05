//! Camera-relative two-bone solve for the held-item melee rig.
use glam::{Quat, Vec3};

// The centre and long axis of the cuff in the authored hand mesh.
pub(super) const CUFF: Vec3 = Vec3::new(0.105, -0.070, 0.0);
pub(super) const SLEEVE: Vec3 = Vec3::new(0.130, -0.137, -0.015);

const UPPER_ARM: f32 = 0.33;
const FOREARM: f32 = 0.37;
const MAX_WRIST_BEND: f32 = 0.68;

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub grip: Vec3,
    pub turn: Quat,
    pub arm: Option<Arm>,
}

impl Placement {
    pub fn carry(grip: Vec3, turn: Quat) -> Self {
        Self { grip, turn, arm: None }
    }

    pub fn reach(self, shoulder: Vec3, pole: Vec3, scale: f32, weight: f32, shafted: bool) -> Self {
        let cuff = CUFF * scale;
        let wrist = self.grip + self.turn * cuff;
        let reach = wrist - shoulder;
        let direction = reach.try_normalize().unwrap_or(Vec3::NEG_Z);
        let distance = reach.length().clamp(
            (UPPER_ARM - FOREARM).abs() + 0.015,
            UPPER_ARM + FOREARM - 0.02,
        );
        let wrist_target = shoulder + direction * distance;
        // Intersect the two constant-length limb segments in the elbow plane.
        let along = (UPPER_ARM.powi(2) - FOREARM.powi(2) + distance.powi(2)) / (2.0 * distance);
        let bend = (UPPER_ARM.powi(2) - along.powi(2)).max(0.0).sqrt();
        let outward = (pole - direction * pole.dot(direction)).try_normalize()
            .unwrap_or_else(|| direction.any_orthonormal_vector());
        let elbow = shoulder + direction * along + outward * bend;

        let cuff_axis = self.turn * SLEEVE.normalize();
        let forearm_axis = (elbow - wrist_target).normalize();
        // Roll a handled item in the palm's frame first. This preserves the
        // direction of the blade or head while fitting the wrist to the reach.
        let shaft = self.turn * Vec3::Y;
        let roll = if shafted {
            (1.6 * shaft.dot(cuff_axis.cross(forearm_axis))).clamp(-0.65, 0.65)
        } else {
            0.0
        };
        let roll = Quat::from_axis_angle(shaft, roll);
        let correction = Quat::from_rotation_arc(roll * cuff_axis, forearm_axis);
        let (axis, angle) = correction.to_axis_angle();
        let bend = Quat::from_axis_angle(axis, (angle - MAX_WRIST_BEND).max(0.0));
        let corrected_turn = self.turn.slerp(bend * roll * self.turn, weight);
        Self {
            grip: wrist.lerp(wrist_target, weight) - corrected_turn * cuff,
            turn: corrected_turn,
            arm: Some(Arm { shoulder, elbow }),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Arm {
    pub shoulder: Vec3,
    pub elbow: Vec3,
}

impl Arm {
    /// Sleeve centre and tangent in the wrist frame. The last cloth panels
    /// continue up the upper arm, so a visible elbow has a continuous silhouette.
    pub fn sleeve(self, u: f32) -> (Vec3, Vec3) {
        const ELBOW: f32 = 0.77;
        const ROUND: f32 = 0.08;
        let upper = self.shoulder - self.elbow;
        if u <= ELBOW - ROUND {
            return (self.elbow * (u / ELBOW), self.elbow);
        }
        if u >= ELBOW + ROUND {
            return (self.elbow + upper * ((u - ELBOW) / (1.0 - ELBOW)), upper);
        }
        let t = (u - (ELBOW - ROUND)) / (2.0 * ROUND);
        let before = self.elbow * ((ELBOW - ROUND) / ELBOW);
        let after = self.elbow + upper * (ROUND / (1.0 - ELBOW));
        let a = before.lerp(self.elbow, t);
        let b = self.elbow.lerp(after, t);
        (a.lerp(b, t), b - a)
    }
}
