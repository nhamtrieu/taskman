//! Window icon, rasterised in code from the same shape as `assets/taskman.svg`.

const PTS: [(f32, f32); 7] = [
    (20.0, 96.0),
    (36.0, 84.0),
    (50.0, 90.0),
    (64.0, 52.0),
    (78.0, 70.0),
    (92.0, 38.0),
    (108.0, 58.0),
];

fn line_y(x: f32) -> Option<f32> {
    PTS.windows(2).find(|w| x >= w[0].0 && x <= w[1].0).map(|w| {
        let t = (x - w[0].0) / (w[1].0 - w[0].0);
        w[0].1 + t * (w[1].1 - w[0].1)
    })
}

fn seg_dist(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((p.0 - a.0 - t * dx).powi(2) + (p.1 - a.1 - t * dy).powi(2)).sqrt()
}

pub fn icon() -> egui::IconData {
    const N: u32 = 128;
    let mut rgba = Vec::with_capacity((N * N * 4) as usize);
    for y in 0..N {
        for x in 0..N {
            let p = (x as f32 + 0.5, y as f32 + 0.5);
            // Rounded square 6..122 with radius 22.
            let (cx, cy) = (p.0.clamp(28.0, 100.0), p.1.clamp(28.0, 100.0));
            let inside = ((p.0 - cx).powi(2) + (p.1 - cy).powi(2)).sqrt() <= 22.0;
            if !inside {
                rgba.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mut c = [0x1d as f32, 0x27 as f32, 0x33 as f32];
            let blend = |c: &mut [f32; 3], to: [f32; 3], a: f32| {
                for i in 0..3 {
                    c[i] = c[i] * (1.0 - a) + to[i] * a;
                }
            };
            let blue = [0x4c as f32, 0xa3 as f32, 0xde as f32];
            if (20.0..=108.0).contains(&p.0) && [44.0f32, 68.0, 92.0].iter().any(|g| (p.1 - g).abs() < 1.0) {
                c = [0x2e as f32, 0x3d as f32, 0x4f as f32];
            }
            if let Some(ly) = line_y(p.0)
                && p.1 > ly
                && p.1 < 106.0
            {
                blend(&mut c, blue, 0.3);
            }
            let d = PTS.windows(2).map(|w| seg_dist(p, w[0], w[1])).fold(f32::MAX, f32::min);
            if d < 3.5 {
                blend(&mut c, blue, (3.5 - d).min(1.0));
            }
            rgba.extend_from_slice(&[c[0] as u8, c[1] as u8, c[2] as u8, 255]);
        }
    }
    egui::IconData {
        rgba,
        width: N,
        height: N,
    }
}
