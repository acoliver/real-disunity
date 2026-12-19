//! Fixed-step applications on the retained viewer. The application supplies
//! resources on the initial zero-step frame and instances on every frame.
//! Use [`run`] with explicit [`Options`] or opt in to [`parse`] for CLI tools.

mod audio;
mod host;
pub mod scene;
pub mod ui;

pub use audio::wav;
pub use host::{Options, parse, run};
pub use scene::{Camera, Environment, Kind, Material, Object, PointLight, Primitive, Texture};
pub use ui::Quad;

/// Application-owned state. Consume pressed edges on the first step only.
pub trait Application {
    /// Return the frame, sound commands and a request to exit, respectively.
    fn frame(
        &mut self,
        steps: i32,
        held: i32,
        pressed: i32,
    ) -> Result<(Frame, Sounds, bool), String>;
}

#[derive(Default, Clone)]
pub struct Frame {
    /// Read on the initial frame only.
    pub setup: Setup,
    pub objects: Vec<Object>,
    pub camera: Camera,
    pub ui: Vec<Quad>,
}

/// Resource indices are zero-based. All dimensions are millimeters except
/// `canvas`, the reference width and height for screen-space quads.
#[derive(Default, Clone)]
pub struct Setup {
    pub keys: std::collections::BTreeMap<String, i32>,
    pub canvas: [i32; 2],
    pub meshes: Vec<Primitive>,
    pub materials: Vec<Material>,
    pub lights: Vec<PointLight>,
    pub environment: Environment,
}

/// Register WAV bytes by ID, optionally stop all voices, then play by ID
/// at a gain of 0–100 percent. The engine owns decoded clips.
#[derive(Default)]
pub struct Sounds {
    pub clips: Vec<(i32, Vec<u8>)>,
    pub plays: Vec<(i32, i32)>,
    pub stop: bool,
}
