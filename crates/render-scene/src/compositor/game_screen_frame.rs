//! A frame whose scene is the game's own screen.
//!
//! A player draws the game into a render texture its host calls the screen. This entry samples
//! that texture in the frame's opaque pass in place of the stock scene, so the screen reaches the
//! window without a CPU readback, and the UI overlay still draws over it after the output stage.
//! The stock scene's draws are not encoded in a frame the screen covers.
//!
//! The sampling pass is a borrowed feature built once by [`GameScreenPass`], not one registered
//! on the renderer, so frames that show the stock scene never see it.

#[cfg(feature = "test-support")]
use super::game_screen_sampling::GameScreenSampling;
#[cfg(feature = "test-support")]
use super::game_screen_sampling::SamplingRefusal;
use super::offscreen::take_offscreen;
use super::{FrameRenderer, GameScreenComposite};
use crate::draw::SceneGpu;
#[cfg(feature = "test-support")]
use std::{cell::RefCell, rc::Rc};
#[cfg(feature = "test-support")]
use worldrunner_render_gpu::submission::SubmissionAuthority;
use worldrunner_render_post::{
    AttachmentView, BorrowedFeature, BuildContext, FeatureDeclaration, FrameError, FrameFeature,
    FramePlan, OperationsGroup, PassDeclaration, PassEntry, PassSlot, PreparedFeature, ResourceRef,
};

const ENTRY: PassEntry = PassEntry::new(PassSlot::Opaque);

/// The pass that samples a game screen, built for one target format and reused by every frame
/// that shows a screen in that format.
pub struct GameScreenPass {
    resource: ResourceRef,
    format: wgpu::TextureFormat,
    declaration: FeatureDeclaration,
    prepared: Box<dyn PreparedFeature>,
    #[cfg(feature = "test-support")]
    sampling: Rc<RefCell<GameScreenSampling>>,
}

impl GameScreenPass {
    /// The pass for the renderer's scene colour format, naming the screen `resource` in frame
    /// plans. The operations that write the screen export that same name.
    ///
    /// # Errors
    /// Fails when the device cannot build the composite for that format.
    pub(super) fn new(
        renderer: &FrameRenderer,
        device: &wgpu::Device,
        resource: ResourceRef,
    ) -> Result<Self, FrameError> {
        let targets = renderer.targets();
        let format = targets.scene().texture().format();
        let feature = GameScreenComposite::new(resource, ENTRY, format);
        #[cfg(feature = "test-support")]
        let sampling = feature.sampling();
        let prepared = feature.build(&BuildContext { device, targets })?;
        Ok(Self {
            resource,
            format,
            declaration: feature.declare(),
            prepared,
            #[cfg(feature = "test-support")]
            sampling,
        })
    }

    /// The scene colour format the pass draws into. A renderer whose scene colour changes needs a
    /// new pass.
    #[must_use]
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    /// Arms one observation of the original retained-screen preparation and draw.
    /// Finish it with [`Self::finish_sampling`] after the frame call returns or unwinds.
    #[cfg(feature = "test-support")]
    pub fn arm_sampling(
        &mut self,
        screen: &wgpu::Texture,
        target: &AttachmentView,
        authority: &SubmissionAuthority,
    ) -> Result<(), SamplingRefusal> {
        self.sampling
            .borrow_mut()
            .arm(screen, target, authority, self.format)
    }

    /// Consumes the observation armed for this pass. Missing preparation or draw fails closed.
    #[cfg(feature = "test-support")]
    pub fn finish_sampling(&mut self) -> Option<Result<(), SamplingRefusal>> {
        self.sampling.borrow_mut().finish()
    }
}

/// What one frame shows of the game's screen.
pub struct GameScreenFrame<'a> {
    pub pass: &'a mut GameScreenPass,
    /// The screen: a single-sample `Rgba8UnormSrgb` texture the pass can sample, rows bottom first.
    pub screen: &'a wgpu::Texture,
    /// Whether work submitted before this frame already wrote the screen. Without it the frame's
    /// admitted offscreen operations must export the screen as the pass's resource name; a frame
    /// with neither is refused by the plan's validation, as a read with no producer.
    pub retained: bool,
    /// The scene colour the frame draws into.
    pub color: &'a AttachmentView,
}

/// Encodes a frame that shows the screen in place of the stock scene.
///
/// The scene's offscreen operations are taken as the stock path takes them and run before the
/// opaque pass, in the same encoder. Admitted player program draws are refused by name: they draw
/// into the stock scene, which this frame does not encode. The scene's UI overlay is prepared as
/// for a stock frame, so the output stage draws it over the screen.
///
/// # Errors
/// The errors of the frozen plan, and by name an arena that retired since admission.
pub(super) fn encode_game_screen(
    renderer: &mut FrameRenderer,
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    scene: &mut SceneGpu,
    frame: GameScreenFrame<'_>,
) -> Result<(), FrameError> {
    let GameScreenFrame {
        pass,
        screen,
        retained,
        color,
    } = frame;
    #[cfg(feature = "test-support")]
    let sampling = pass.sampling.clone();
    #[cfg(feature = "test-support")]
    let attempt = sampling.borrow().begin_attempt();
    let programs = scene.take_programs();
    let offscreen = take_offscreen(scene, encoder)?;
    if programs.is_some() {
        return Err(FrameError::UnsupportedEffect(
            "player program draws with the game screen",
        ));
    }
    renderer.prepare_scene_inputs(device, scene);
    let group = offscreen.as_ref().map(|work| OperationsGroup {
        before: Some(ENTRY),
        work,
    });
    let mut screen_view = AttachmentView::new(pass.resource, screen)?;
    // Exported views must be marked retained. The plan only makes their contents
    // readable after the group that produces them, including on the first write.
    if retained
        || group.as_ref().is_some_and(|g| {
            g.work
                .produces()
                .iter()
                .any(|out| out.resource == pass.resource)
        })
    {
        screen_view = screen_view.with_retained_contents();
    }
    #[cfg(feature = "test-support")]
    sampling
        .borrow_mut()
        .begin(encoder, screen, color, retained, renderer.clear_color);
    let mut opaque = PassDeclaration::new(PassSlot::Opaque);
    opaque.color = Some(renderer.color_attachment(color.resource(), color));
    let views = [color.clone(), screen_view];
    let result = renderer.encode_frozen(
        device,
        encoder,
        &FramePlan {
            entries: worldrunner_render_post::FrameEntries::Declared(std::slice::from_ref(&opaque)),
            views: &views,
            requested: &[],
            operations: group.as_slice(),
        },
        &mut [BorrowedFeature {
            declaration: pass.declaration.clone(),
            prepared: &mut *pass.prepared,
        }],
    );
    #[cfg(feature = "test-support")]
    {
        sampling.borrow().returned(result.is_ok(), encoder);
        if let Some(attempt) = attempt {
            attempt.complete();
        }
    }
    result
}
