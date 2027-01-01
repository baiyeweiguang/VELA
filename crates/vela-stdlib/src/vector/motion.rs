//! Interpolation shared by keyframes and SVG tracks.
pub fn lerp(x: f64, y: f64, p: f64) -> f64 {
    let delta = y - x;
    if p == 0. {
        x
    } else if p == 1. {
        y
    } else if delta.is_finite() {
        x + delta * p
    } else {
        x * (1. - p) + y * p
    }
}
pub fn ease([x1, y1, x2, y2]: [f64; 4], p: f64) -> f64 {
    if p <= 0. || p >= 1. {
        return p;
    }
    let bezier = |t: f64, a, b| 3. * t * (1. - t) * ((1. - t) * a + t * b) + t * t * t;
    let (mut a, mut b) = (0., 1.);
    for _ in 0..52 {
        let m = (a + b) * 0.5;
        if bezier(m, x1, x2) < p {
            a = m
        } else {
            b = m
        }
    }
    bezier((a + b) * 0.5, y1, y2)
}

pub fn easing_curve(name: &str) -> Option<[f64; 4]> {
    match name {
        "ease-in" => Some([0.42, 0., 1., 1.]),
        "ease-out" => Some([0., 0., 0.58, 1.]),
        "ease-in-out" => Some([0.42, 0., 0.58, 1.]),
        _ => None,
    }
}

// Interpolate in premultiplied sRGB, with straight alpha at the CSS boundary.
pub fn mix_color(a: [u8; 4], b: [u8; 4], p: f64) -> [u8; 4] {
    let alpha = lerp(a[3] as f64, b[3] as f64, p);
    let mut out = [0; 4];
    out[3] = alpha.round() as u8;
    if out[3] != 0 {
        for i in 0..3 {
            let x = a[i] as f64 * a[3] as f64;
            let y = b[i] as f64 * b[3] as f64;
            out[i] = (lerp(x, y, p) / alpha).round() as u8;
        }
    }
    out
}
