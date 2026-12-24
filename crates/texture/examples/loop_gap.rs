//! Time a looping video needs to show its first picture again.
//!
//! Each pass plays the clip to its end, then restarts it as the player does at a loop. The
//! printed times cover the restart up to the first decoded picture. A game adds the wait for
//! its next update and the sound already queued in the device.
//!
//! ```text
//! cargo run --release -p worldrunner-texture --example loop_gap -- clip.ivf [passes]
//! ```
use std::{
    fs::File,
    io::BufReader,
    time::{Duration, Instant},
};

use worldrunner_texture::video::{VideoCore, Vp8Decoder};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: loop_gap clip.ivf [passes]")?;
    let passes: usize = args.next().map_or(Ok(50), |passes| passes.parse())?;
    let decoder = Vp8Decoder::open(BufReader::new(File::open(path)?))?;
    let mut core = VideoCore::new(Box::new(decoder));
    let mut restarts = Vec::new();
    core.start()?;
    for _ in 0..passes {
        while core.update(Duration::MAX)?.is_none() {
            core.wait_for_next_frame()?;
        }
        let ended = Instant::now();
        core.stop();
        core.start()?;
        core.wait_for_next_frame()?;
        restarts.push(ended.elapsed());
    }
    restarts.sort_unstable();
    let last = restarts.len().checked_sub(1).ok_or("no passes")?;
    println!(
        "{:?}, {passes} restarts: median {:?}, 95th percentile {:?}, longest {:?}",
        core.info().size,
        restarts[last / 2],
        restarts[last * 95 / 100],
        restarts[last]
    );
    Ok(())
}
