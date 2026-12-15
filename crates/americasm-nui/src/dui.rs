//! DUI placement: the CSS `matrix3d` that maps a DUI page of `w` x `h` CSS pixels onto four
//! screen points (a 2D sprite rectangle, or a quad in the world projected on screen).
//!
//! The mapping is the projective transform of a rectangle onto a quad (the usual square-to-quad
//! homography), written as the 4x4 matrix CSS takes, column-major.

/// The four screen corners, in CSS pixels, that the page's top-left, top-right, bottom-right and
/// bottom-left corners go to.
pub type Quad = [[f32; 2]; 4];

/// The `matrix3d` (column-major) placing a `w` x `h` page on `quad`, or `None` when the quad is
/// degenerate (no area) or a number is not finite.
pub fn quad_matrix3d(w: f32, h: f32, quad: &Quad) -> Option<[f32; 16]> {
    if !(w > 0.0 && h > 0.0) || quad.iter().flatten().any(|v| !v.is_finite()) {
        return None;
    }
    let [[x0, y0], [x1, y1], [x2, y2], [x3, y3]] = quad.map(|p| p.map(f64::from));
    // Unit square (0,0),(1,0),(1,1),(0,1) onto the quad.
    let (dx1, dx2, dx3) = (x1 - x2, x3 - x2, x0 - x1 + x2 - x3);
    let (dy1, dy2, dy3) = (y1 - y2, y3 - y2, y0 - y1 + y2 - y3);
    let (g, hh) = if dx3.abs() < 1e-9 && dy3.abs() < 1e-9 {
        (0.0, 0.0)
    } else {
        let den = dx1 * dy2 - dx2 * dy1;
        if den.abs() < 1e-12 {
            return None;
        }
        ((dx3 * dy2 - dx2 * dy3) / den, (dx1 * dy3 - dx3 * dy1) / den)
    };
    let a = x1 - x0 + g * x1;
    let b = x3 - x0 + hh * x3;
    let d = y1 - y0 + g * y1;
    let e = y3 - y0 + hh * y3;
    // Area check: the quad must not collapse to a line.
    if (a * e - b * d).abs() < 1e-6 {
        return None;
    }
    let (w, h) = (f64::from(w), f64::from(h));
    let m = [
        a / w,
        d / w,
        0.0,
        g / w,
        b / h,
        e / h,
        0.0,
        hh / h,
        0.0,
        0.0,
        1.0,
        0.0,
        x0,
        y0,
        0.0,
        1.0,
    ];
    let out = m.map(|v| v as f32);
    out.iter().all(|v| v.is_finite()).then_some(out)
}

/// The quad of a screen rectangle `x, y, width, height` (CSS pixels, top-left based) turned by
/// `heading_deg` around its centre: the `DrawSprite` placement.
pub fn sprite_quad(x: f32, y: f32, width: f32, height: f32, heading_deg: f32) -> Quad {
    let (cx, cy) = (x + width / 2.0, y + height / 2.0);
    let (s, c) = heading_deg.to_radians().sin_cos();
    let corner = |dx: f32, dy: f32| [cx + dx * c - dy * s, cy + dx * s + dy * c];
    let (hw, hh) = (width / 2.0, height / 2.0);
    [
        corner(-hw, -hh),
        corner(hw, -hh),
        corner(hw, hh),
        corner(-hw, hh),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies a matrix3d (column-major) to the page point (x, y).
    fn apply(m: &[f32; 16], x: f32, y: f32) -> [f32; 2] {
        let w = m[3] * x + m[7] * y + m[15];
        [
            (m[0] * x + m[4] * y + m[12]) / w,
            (m[1] * x + m[5] * y + m[13]) / w,
        ]
    }

    fn close(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 0.05 && (a[1] - b[1]).abs() < 0.05
    }

    #[test]
    fn the_page_corners_land_on_the_quad() {
        let quad = [
            [100.0, 50.0],
            [700.0, 120.0],
            [650.0, 500.0],
            [130.0, 420.0],
        ];
        let m = quad_matrix3d(1280.0, 720.0, &quad).unwrap();
        assert!(close(apply(&m, 0.0, 0.0), quad[0]));
        assert!(close(apply(&m, 1280.0, 0.0), quad[1]));
        assert!(close(apply(&m, 1280.0, 720.0), quad[2]));
        assert!(close(apply(&m, 0.0, 720.0), quad[3]));
    }

    #[test]
    fn a_rectangle_is_a_plain_scale_and_move() {
        let quad = sprite_quad(10.0, 20.0, 640.0, 360.0, 0.0);
        let m = quad_matrix3d(1280.0, 720.0, &quad).unwrap();
        assert!((m[0] - 0.5).abs() < 1e-6 && (m[5] - 0.5).abs() < 1e-6);
        assert!(m[3].abs() < 1e-9 && m[7].abs() < 1e-9);
        assert!(close([m[12], m[13]], [10.0, 20.0]));
    }

    #[test]
    fn a_turned_sprite_keeps_its_centre() {
        let quad = sprite_quad(100.0, 100.0, 200.0, 100.0, 90.0);
        let m = quad_matrix3d(200.0, 100.0, &quad).unwrap();
        assert!(close(apply(&m, 100.0, 50.0), [200.0, 150.0]));
    }

    #[test]
    fn degenerate_quads_are_refused() {
        let line = [[0.0, 0.0], [10.0, 0.0], [20.0, 0.0], [30.0, 0.0]];
        assert!(quad_matrix3d(100.0, 100.0, &line).is_none());
        let nan = [[f32::NAN, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        assert!(quad_matrix3d(100.0, 100.0, &nan).is_none());
        assert!(quad_matrix3d(0.0, 100.0, &sprite_quad(0.0, 0.0, 1.0, 1.0, 0.0)).is_none());
    }
}
