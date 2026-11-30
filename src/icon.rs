//! The bell icon, drawn in code (tray, window and Windows exe icon).
//! Also included by build.rs to create the .ico of the Windows exe.

/// ARGB32 pixels in network byte order (as StatusNotifierItem wants them).
pub struct Icon {
    pub width: i32,
    pub height: i32,
    pub data: Vec<u8>,
}

impl Icon {
    /// The pixels as RGBA.
    #[allow(dead_code)]
    pub fn rgba(&self) -> Vec<u8> {
        self.data.chunks_exact(4).flat_map(|p| [p[1], p[2], p[3], p[0]]).collect()
    }
}

/// Coverage of a pixel centre (u, v in 0..1) by the bell shape.
fn in_bell(u: f32, v: f32) -> bool {
    let dx = u - 0.5;
    let circle = |cx: f32, cy: f32, r: f32| (u - cx).powi(2) + (v - cy).powi(2) <= r * r;
    // Knob, dome, flared body, rim, clapper.
    circle(0.5, 0.13, 0.06)
        || circle(0.5, 0.36, 0.19)
        || ((0.36..=0.74).contains(&v) && dx.abs() <= 0.19 + 0.13 * ((v - 0.36) / 0.38).powi(2))
        || ((0.70..=0.79).contains(&v) && dx.abs() <= 0.38)
        || circle(0.5, 0.84, 0.08)
}

/// ARGB32 (network byte order) bell icon of size `s`, 4x4 supersampled.
pub fn bell_icon(s: i32, badge: bool) -> Icon {
    const BELL: [u8; 3] = [0xF2, 0xB1, 0x1A];
    const DOT: [u8; 3] = [0xE5, 0x2B, 0x2B];
    let n = s as usize;
    let mut data = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let (mut bell, mut dot) = (0u32, 0u32);
            for sy in 0..4 {
                for sx in 0..4 {
                    let u = (x as f32 + (sx as f32 + 0.5) / 4.0) / n as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / 4.0) / n as f32;
                    if badge && (u - 0.78).powi(2) + (v - 0.22).powi(2) <= 0.2f32.powi(2) {
                        dot += 1;
                    } else if in_bell(u, v) {
                        bell += 1;
                    }
                }
            }
            let a = bell + dot;
            if a == 0 {
                data.extend_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            let mix = |i: usize| ((BELL[i] as u32 * bell + DOT[i] as u32 * dot) / a) as u8;
            data.extend_from_slice(&[(a * 255 / 16) as u8, mix(0), mix(1), mix(2)]);
        }
    }
    Icon { width: s, height: s, data }
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_shape() {
        let i = super::bell_icon(32, false);
        assert_eq!(i.data.len(), 32 * 32 * 4);
        assert_eq!(i.data[0], 0); // corner transparent
        assert_eq!(i.data[((12 * 32 + 16) * 4) as usize], 255); // dome opaque
        let b = super::bell_icon(32, true);
        assert_eq!(b.data[((7 * 32 + 25) * 4 + 1) as usize], 0xE5); // red dot
    }
}
