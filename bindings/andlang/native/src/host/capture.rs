use std::{
    cell::RefCell,
    fs,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};
use worldrunner::scene::{gpu::offscreen::RgbaImage, viewer};

use crate::{Frame, Sounds};

use super::{args::Options, script::InputScript};

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct CaptureProgress {
    request: Option<u64>,
    image: Option<Result<RgbaImage, String>>,
}

struct CaptureDriver {
    client: crate::Client,
    initial: Option<(Frame, Sounds, bool)>,
    script: InputScript,
    ticks: u64,
    wav: Option<std::path::PathBuf>,
    progress: Rc<RefCell<CaptureProgress>>,
    started: bool,
}

impl CaptureDriver {
    fn prepare(&mut self, host: &mut viewer::RetainedHost) -> Result<(), String> {
        let (initial, sounds, initial_exit) = self
            .initial
            .take()
            .ok_or_else(|| "capture session was initialized more than once".to_owned())?;
        let mut audio = crate::audio::Offline::new()?;
        audio.dispatch(sounds)?;
        let mut samples = Vec::new();
        let mut final_frame = initial.clone();
        let mut ticks_run = 0_u64;
        for tick in 0..self.ticks {
            if initial_exit && ticks_run == 0 {
                break;
            }
            let (held, pressed) = self.script.input_at(tick);
            let (next, sounds, exit) = self.client.frame(1, held, pressed)?;
            audio.dispatch(sounds)?;
            if exit {
                break;
            }
            crate::scene::validate_fixed_layout(&initial, &next)?;
            audio.advance(self.wav.as_ref().map(|_| &mut samples));
            final_frame = next;
            ticks_run += 1;
        }
        if let Some(path) = &self.wav {
            fs::write(path, crate::wav(&samples)).map_err(|e| e.to_string())?;
        }
        crate::scene::update(host, &initial, &final_frame)?;
        crate::ui::show(host, &final_frame.ui)?;
        host.set_render_clock(viewer::RenderClock::Fixed(Duration::from_nanos(
            ticks_run.saturating_mul(1_000_000_000) / 60,
        )));
        let generation = host.accepted_generation();
        let request = host
            .request_capture(generation)
            .map_err(|error| error.to_string())?;
        self.progress.borrow_mut().request = Some(request);
        Ok(())
    }
}

impl viewer::RetainedDriver for CaptureDriver {
    fn update(
        &mut self,
        host: &mut viewer::RetainedHost,
        _tick: &viewer::RetainedTick,
    ) -> Result<(), String> {
        if !self.started {
            self.started = true;
            self.prepare(host)?;
        }
        Ok(())
    }

    fn event(
        &mut self,
        _host: &mut viewer::RetainedEventHost<'_>,
        event: &viewer::RetainedEvent,
    ) -> Result<(), String> {
        if let viewer::RetainedEvent::Capture { id, outcome, .. } = event
            && self.progress.borrow().request == Some(*id)
        {
            let result = match outcome {
                viewer::RetainedCaptureOutcome::Completed { image, .. } => Ok(image.clone()),
                viewer::RetainedCaptureOutcome::Cancelled => {
                    Err("retained capture was cancelled".into())
                }
                viewer::RetainedCaptureOutcome::RecipeCompleted { .. } => {
                    Err("unexpected retained recipe capture result".into())
                }
            };
            self.progress.borrow_mut().image = Some(result);
        }
        Ok(())
    }
}

pub(crate) fn run(mut client: crate::Client, title: &str, options: Options) -> Result<(), String> {
    let Options {
        capture,
        wav,
        ticks,
        script,
        size,
    } = options;
    let capture_path = capture.ok_or_else(|| "capture path is required".to_owned())?;
    let script = read_script(script.as_deref())?;
    let (initial, sounds, exit) = client.frame(0, 0, 0)?;
    let host = crate::scene::create(&initial, title, size[0], size[1])?;
    let progress = Rc::new(RefCell::new(CaptureProgress::default()));
    let mut driver = CaptureDriver {
        client,
        initial: Some((initial, sounds, exit)),
        script,
        ticks: ticks.unwrap_or(0),
        wav,
        progress: progress.clone(),
        started: false,
    };
    let mut run = host
        .windowless(&mut driver, None)
        .map_err(|error| error.to_string())?;
    let image = drive_capture(&mut run, &progress)?;
    write_png(&capture_path, &image)
}

fn read_script(path: Option<&Path>) -> Result<InputScript, String> {
    let Some(path) = path else {
        return Ok(InputScript::default());
    };
    let source = fs::read_to_string(path)
        .map_err(|error| format!("cannot read input script {}: {error}", path.display()))?;
    InputScript::parse(&source)
}

fn drive_capture(
    run: &mut viewer::WindowlessRetained<'_>,
    progress: &Rc<RefCell<CaptureProgress>>,
) -> Result<RgbaImage, String> {
    let started = Instant::now();
    loop {
        run.frame().map_err(|error| error.to_string())?;
        run.poll().map_err(|error| error.to_string())?;
        if let Some(image) = progress.borrow_mut().image.take() {
            let shutdown = run.shutdown().map_err(|error| error.to_string());
            let image = image?;
            shutdown?;
            return Ok(image);
        }
        if started.elapsed() >= CAPTURE_TIMEOUT {
            let _ = run.shutdown();
            return Err("retained capture did not complete within 60 seconds".into());
        }
        std::thread::yield_now();
    }
}

fn write_png(path: &Path, image: &RgbaImage) -> Result<(), String> {
    let expected_bytes = u64::from(image.viewport.width)
        .checked_mul(u64::from(image.viewport.height))
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| "captured image dimensions overflow".to_owned())?;
    if u64::try_from(image.pixels.len()).ok() != Some(expected_bytes) {
        return Err("captured image has an invalid RGBA byte count".into());
    }
    let file = fs::File::create(path)
        .map_err(|error| format!("cannot create PNG {}: {error}", path.display()))?;
    let mut encoder = png::Encoder::new(
        std::io::BufWriter::new(file),
        image.viewport.width,
        image.viewport.height,
    );
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder
        .write_header()
        .and_then(|mut writer| writer.write_image_data(&image.pixels))
        .map_err(|error| format!("cannot encode PNG {}: {error}", path.display()))
}
