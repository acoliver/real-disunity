use super::{args::Options, script::InputScript};
use crate::{
    RenderClock, RetainedDriver, RetainedEvent, RetainedEventHost, RetainedHost, RetainedTick,
};
use std::{
    cell::RefCell,
    fs,
    path::Path,
    rc::Rc,
    time::{Duration, Instant},
};
use worldrunner_render_scene::offscreen::RgbaImage;

const CAPTURE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Default)]
struct CaptureProgress {
    request: Option<u64>,
    image: Option<Result<RgbaImage, String>>,
}

struct CaptureDriver<'a> {
    application: &'a mut dyn crate::desktop::Application,
    initial: Option<(crate::desktop::Frame, crate::desktop::Sounds, bool)>,
    script: InputScript,
    ticks: u64,
    hz: u32,
    wav: Option<std::path::PathBuf>,
    progress: Rc<RefCell<CaptureProgress>>,
    started: bool,
}

impl CaptureDriver<'_> {
    fn prepare(&mut self, host: &mut RetainedHost) -> Result<(), String> {
        let (initial, sounds, initial_exit) = self
            .initial
            .take()
            .ok_or_else(|| "capture session was initialized more than once".to_owned())?;
        let mut audio = crate::desktop::audio::Offline::new()?;
        audio.dispatch(sounds)?;
        let mut samples = Vec::new();
        let mut final_frame = None;
        let mut ticks_run = 0_u64;
        for tick in 0..self.ticks {
            if initial_exit && ticks_run == 0 {
                break;
            }
            let (held, pressed) = self.script.input_at(tick);
            let (next, sounds, exit) = self.application.frame(1, held, pressed)?;
            audio.dispatch(sounds)?;
            if exit {
                break;
            }
            crate::desktop::scene::validate(
                &next,
                initial.setup.meshes.len(),
                initial.setup.materials.len(),
            )?;
            audio.advance(self.hz, self.wav.as_ref().map(|_| &mut samples));
            final_frame = Some(next);
            ticks_run += 1;
        }
        if let Some(path) = &self.wav {
            fs::write(path, crate::desktop::audio::wav(&samples))
                .map_err(|error| format!("cannot write WAV {}: {error}", path.display()))?;
        }
        let final_frame = final_frame.as_ref().unwrap_or(&initial);
        crate::desktop::scene::update(host, &initial, final_frame)?;
        crate::desktop::ui::show(host, &final_frame.ui, initial.setup.canvas)?;
        host.set_render_clock(RenderClock::Fixed(Duration::from_nanos(
            u64::try_from(u128::from(ticks_run) * 1_000_000_000 / u128::from(self.hz))
                .expect("capture time fits Duration"),
        )));
        let generation = host.accepted_generation();
        let request = host
            .request_capture(generation)
            .map_err(|error| error.to_string())?;
        self.progress.borrow_mut().request = Some(request);
        Ok(())
    }
}

impl RetainedDriver for CaptureDriver<'_> {
    fn update(&mut self, host: &mut RetainedHost, _tick: &RetainedTick) -> Result<(), String> {
        if !self.started {
            self.started = true;
            self.prepare(host)?;
        }
        Ok(())
    }

    fn event(
        &mut self,
        _host: &mut RetainedEventHost<'_>,
        event: &RetainedEvent,
    ) -> Result<(), String> {
        if let RetainedEvent::Capture { id, outcome, .. } = event
            && self.progress.borrow().request == Some(*id)
        {
            let image = match outcome {
                crate::RetainedCaptureOutcome::Completed { image, .. } => Ok(image.clone()),
                crate::RetainedCaptureOutcome::Cancelled => {
                    Err("retained capture was cancelled".into())
                }
                crate::RetainedCaptureOutcome::RecipeCompleted { .. } => {
                    Err("unexpected retained recipe capture result".into())
                }
            };
            self.progress.borrow_mut().image = Some(image);
        }
        Ok(())
    }
}

pub(super) fn run(
    application: &mut dyn crate::desktop::Application,
    title: &str,
    options: Options,
) -> Result<(), String> {
    let capture_path = options
        .capture
        .ok_or_else(|| "capture path is required".to_owned())?;
    let script_source = options
        .script
        .as_deref()
        .map(fs::read_to_string)
        .transpose()
        .map_err(|error| format!("cannot read input script: {error}"))?;
    let (initial, sounds, exit) = application.frame(0, 0, 0)?;
    let script = InputScript::parse(
        script_source.as_deref().unwrap_or_default(),
        &initial.setup.keys,
    )?;
    let host = crate::desktop::scene::create(&initial, title, options.size[0], options.size[1])?;
    let progress = Rc::new(RefCell::new(CaptureProgress::default()));
    let mut driver = CaptureDriver {
        application,
        initial: Some((initial, sounds, exit)),
        script,
        ticks: options.ticks.unwrap_or(0),
        hz: options.hz,
        wav: options.wav,
        progress: progress.clone(),
        started: false,
    };
    let mut run = host
        .windowless(&mut driver, None)
        .map_err(|error| error.to_string())?;
    let image = drive_capture(&mut run, &progress)?;
    write_png(&capture_path, &image)
}

fn drive_capture(
    run: &mut crate::WindowlessRetained<'_>,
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
