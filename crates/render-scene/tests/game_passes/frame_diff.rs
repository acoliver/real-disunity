//! Compares two frames of the game-pass rig pixel by pixel and writes them beside each other.
use super::fixture::{Rig, SIZE};

/// The per-pixel difference of two frames: the largest in any channel and how many pixels
/// differ at all.
pub struct Difference {
    pub max: u8,
    pub differing: usize,
}

pub fn difference(stock: &[[u8; 4]], game: &[[u8; 4]]) -> Difference {
    let mut max = 0;
    let mut differing = 0;
    for (a, b) in stock.iter().zip(game) {
        let largest = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap();
        max = max.max(largest);
        differing += usize::from(largest > 0);
    }
    Difference { max, differing }
}

/// Writes the stock frame, the game's frame and their difference, eight times brighter, beside
/// each other as a binary PPM in the test's temporary directory, and returns its path.
pub fn write_side_by_side(name: &str, stock: &[[u8; 4]], game: &[[u8; 4]]) -> std::path::PathBuf {
    let [width, height] = SIZE.map(|side| side as usize);
    let mut data = format!("P6\n{} {height}\n255\n", width * 3).into_bytes();
    for row in 0..height {
        for image in 0..3 {
            for column in 0..width {
                let a = Rig::pixel(stock, column, row);
                let b = Rig::pixel(game, column, row);
                let pixel = match image {
                    0 => [a[0], a[1], a[2]],
                    1 => [b[0], b[1], b[2]],
                    _ => [0, 1, 2].map(|c| a[c].abs_diff(b[c]).saturating_mul(8)),
                };
                data.extend_from_slice(&pixel);
            }
        }
    }
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("{name}.ppm"));
    std::fs::write(&path, data).unwrap();
    path
}
