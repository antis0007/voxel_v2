//! Pure-arithmetic sin/tan with fixed evaluation order (no FMA, no libm),
//! so body maths repeats across platforms. Opt-in via AXIOM_DETMATH=1.
use std::sync::OnceLock;

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("AXIOM_DETMATH").is_ok_and(|v| v == "1"))
}

/// Sine for |x| <= ~pi (callers split angles into quarter turns).
pub(crate) fn sin(x: f32) -> f32 {
    const HALF_PI: f32 = 1.570_796_4;
    let x2 = x * x;
    if x.abs() <= HALF_PI * 0.5 + 0.01 {
        return x * (1.0 + x2 * (-1.0 / 6.0 + x2 * (1.0 / 120.0 + x2 * (-1.0 / 5040.0 + x2 * (1.0 / 362_880.0)))));
    }
    // cos(x - pi/2) shifted
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let r = x.abs() - HALF_PI;
    let r2 = r * r;
    sign * (1.0 + r2 * (-0.5 + r2 * (1.0 / 24.0 + r2 * (-1.0 / 720.0 + r2 * (1.0 / 40_320.0 + r2 * (-1.0 / 3_628_800.0))))))
}

pub(crate) fn cos(x: f32) -> f32 {
    sin(x + 1.570_796_4)
}

pub(crate) fn tan(x: f32) -> f32 {
    sin(x) / cos(x)
}

/// exp for drag terms: vendored Taylor + squaring when enabled; else std.
pub(crate) fn exp(x: f32) -> f32 {
    if !enabled() || !(-20.0..=0.0).contains(&x) { return x.exp(); }
    let y = x * 0.0625;
    let mut r = 1.0 + y * (1.0 + y * (0.5 + y * (1.0 / 6.0 + y * (1.0 / 24.0 + y * (1.0 / 120.0)))));
    for _ in 0..4 { r *= r; }
    r
}

/// Fixed-order normalize; zero for tiny vectors.
pub(crate) fn normalize_or_zero(v: glam::Vec3) -> glam::Vec3 {
    let d = v.x * v.x + v.y * v.y + v.z * v.z;
    if d > 1e-20 { let l = d.sqrt(); glam::Vec3::new(v.x / l, v.y / l, v.z / l) } else { glam::Vec3::ZERO }
}

/// Rotation from scaled axis using vendored sin/cos when enabled; else glam.
pub(crate) fn quat_from_scaled_axis(v: glam::Vec3) -> glam::Quat {
    let a = (v.x * v.x + v.y * v.y + v.z * v.z).sqrt();
    if !enabled() || a > 6.0 { return glam::Quat::from_scaled_axis(v); }
    if a < 1e-9 { return glam::Quat::IDENTITY; }
    let h = a * 0.5;
    let s = sin(h) / a;
    glam::Quat::from_xyzw(v.x * s, v.y * s, v.z * s, cos(h))
}

/// Vendored atan2 (fixed-order polynomial, no libm).
pub(crate) fn atan2(y: f32, x: f32) -> f32 {
    const PI: f32 = std::f32::consts::PI;
    const QUARTER: f32 = std::f32::consts::FRAC_PI_4;
    let (ay, ax) = (y.abs(), x.abs());
    if ax == 0.0 && ay == 0.0 { return 0.0; }
    let (num, den, swap) = if ay > ax { (ax, ay, true) } else { (ay, ax, false) };
    let t = num / den;
    let (u, base) = if t > 0.414_213_6 { ((t - 1.0) / (t + 1.0), QUARTER) } else { (t, 0.0) };
    let u2 = u * u;
    let p = u * (1.0 + u2 * (-1.0 / 3.0 + u2 * (1.0 / 5.0 + u2 * (-1.0 / 7.0 + u2 * (1.0 / 9.0
        + u2 * (-1.0 / 11.0 + u2 * (1.0 / 13.0 + u2 * (-1.0 / 15.0 + u2 * (1.0 / 17.0)))))))));
    let mut a = base + p;
    if swap { a = PI * 0.5 - a; }
    if x < 0.0 { a = PI - a; }
    if y < 0.0 { -a } else { a }
}

/// Euler XYZ (glam convention) from a unit quaternion using vendored maths
/// when enabled; falls back to glam near gimbal lock.
pub(crate) fn to_euler_xyz(q: glam::Quat) -> (f32, f32, f32) {
    if !enabled() { return q.to_euler(glam::EulerRot::XYZ); }
    let m = glam::Mat3::from_quat(q);
    let s = m.z_axis.x;
    if s.abs() > 0.9999 { return q.to_euler(glam::EulerRot::XYZ); }
    let y = atan2(s, (1.0 - s * s).sqrt());
    (atan2(-m.z_axis.y, m.z_axis.z), y, atan2(-m.y_axis.x, m.x_axis.x))
}

#[cfg(test)]
mod tests {
    #[test]
    fn close_to_std() {
        for i in -300..=300 {
            let x = i as f32 * 0.01;
            assert!((super::sin(x) - x.sin()).abs() < 1e-4);
        }
    }
}
