//! A plan the chain admitted is not checked again while a frame repeats it, and anything a check
//! reads that changes makes the frame's plan checked in full again. On wgpu's no-op device.
use super::{IDLE_ADMISSIONS, KEPT, checked};
use crate::{
    AttachmentDeclaration, AttachmentLoad, AttachmentView, CopyOutput, FrameConfig, FrameError,
    FramePlan, PassDeclaration, PassEntry, PassSlot, PostChain, ResourceRef, Resources,
};

const SIZE: [u32; 2] = [8, 8];
const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const COLOR: ResourceRef = ResourceRef::new("color");
const HISTORY: ResourceRef = ResourceRef::new("history");
const IDS: ResourceRef = ResourceRef::new("ids");

struct Rig {
    device: wgpu::Device,
    queue: wgpu::Queue,
    chain: PostChain<CopyOutput>,
}

impl Rig {
    fn new() -> Self {
        let (device, queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let chain = PostChain::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            FrameConfig::new(SIZE, FORMAT, 1),
            Resources::default(),
            CopyOutput::new(&device, FORMAT),
            crate::SceneDepth::Independent,
        )
        .unwrap();
        Self {
            device,
            queue,
            chain,
        }
    }

    fn texture(&self, usage: wgpu::TextureUsages) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d {
                width: SIZE[0],
                height: SIZE[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage,
            view_formats: &[],
        })
    }

    fn target(&self) -> wgpu::Texture {
        self.texture(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING)
    }

    /// Encodes one frame of `passes` bound to `views`, through `encode_frozen` when `frozen`.
    fn frame(
        &mut self,
        passes: &[PassDeclaration],
        views: &[AttachmentView],
        frozen: bool,
    ) -> Result<(), FrameError> {
        let mut encoder =
            worldrunner_render_gpu::submission::SubmissionAuthority::new(self.queue.clone())
                .begin(&self.device)
                .unwrap();
        let plan = FramePlan {
            entries: crate::FrameEntries::Declared(passes),
            views,
            requested: &[],
        };
        let result = if frozen {
            self.chain
                .encode_frozen(&self.device, &mut encoder, &plan, &mut [])
        } else {
            self.chain
                .encode_geometry(&self.device, &mut encoder, &plan, &mut [])
        };
        drop(encoder);
        result
    }

    fn encode(
        &mut self,
        passes: &[PassDeclaration],
        views: &[AttachmentView],
    ) -> Result<(), FrameError> {
        self.frame(passes, views, false)
    }
}

fn attachment(resource: ResourceRef, load: AttachmentLoad) -> AttachmentDeclaration {
    AttachmentDeclaration {
        resource,
        format: FORMAT,
        size: SIZE,
        samples: 1,
        load,
        store: wgpu::StoreOp::Store,
        read_only: false,
    }
}

fn pass(entry: PassEntry, resource: ResourceRef, load: AttachmentLoad) -> PassDeclaration {
    let mut pass = PassDeclaration::nth(entry.slot(), entry.occurrence());
    pass.color = Some(attachment(resource, load));
    pass
}

fn clear(red: f64) -> AttachmentLoad {
    AttachmentLoad::ClearColor(wgpu::Color {
        r: red,
        ..wgpu::Color::BLACK
    })
}

/// One opaque pass clearing the colour target to `red`.
fn clearing(red: f64) -> Vec<PassDeclaration> {
    vec![pass(PassEntry::new(PassSlot::Opaque), COLOR, clear(red))]
}

/// The admissions the chain made on this thread while `frames` ran.
fn admissions(frames: impl FnOnce()) -> usize {
    let before = checked();
    frames();
    checked() - before
}

#[test]
fn an_unchanged_plan_is_checked_once_and_encoded_every_frame() {
    let mut rig = Rig::new();
    let target = rig.target();
    let views = [AttachmentView::new(COLOR, &target).unwrap()];
    let passes = clearing(0.0);
    let made = admissions(|| {
        for _ in 0..3 {
            assert_eq!(rig.encode(&passes, &views), Ok(()));
        }
    });
    assert_eq!(made, 1, "the plan is checked in its first frame only");
}

#[test]
fn a_changed_plan_is_checked_again() {
    let mut rig = Rig::new();
    let target = rig.target();
    let views = [AttachmentView::new(COLOR, &target).unwrap()];
    assert_eq!(rig.encode(&clearing(0.0), &views), Ok(()));
    // The same pass loading the target instead: nothing earlier produced it.
    let loading = vec![pass(
        PassEntry::new(PassSlot::Opaque),
        COLOR,
        AttachmentLoad::Load,
    )];
    let made = admissions(|| {
        assert_eq!(
            rig.encode(&loading, &views),
            Err(FrameError::MissingProducer(COLOR))
        );
    });
    assert_eq!(made, 1, "the changed plan is checked in full");
    // A plan that differs only in a clear value is checked too, and admitted.
    let made = admissions(|| assert_eq!(rig.encode(&clearing(0.5), &views), Ok(())));
    assert_eq!(made, 1);
}

#[test]
fn a_cached_plan_bound_to_an_unsuitable_texture_is_refused() {
    let mut rig = Rig::new();
    let target = rig.target();
    let passes = clearing(0.0);
    let admitted = [AttachmentView::new(COLOR, &target).unwrap()];
    assert_eq!(rig.encode(&passes, &admitted), Ok(()));
    // This frame binds the colour target to a texture nothing may render into.
    let sampled_only = rig.texture(wgpu::TextureUsages::TEXTURE_BINDING);
    let unsuitable = [AttachmentView::new(COLOR, &sampled_only).unwrap()];
    assert_eq!(
        rig.encode(&passes, &unsuitable),
        Err(FrameError::AttachmentView(COLOR))
    );
    // Binding the admitted texture again reuses the admitted plan.
    let made = admissions(|| assert_eq!(rig.encode(&passes, &admitted), Ok(())));
    assert_eq!(made, 0);
    // A fresh view of the admitted texture binds it the same way.
    let fresh = [AttachmentView::new(COLOR, &target).unwrap()];
    let made = admissions(|| assert_eq!(rig.encode(&passes, &fresh), Ok(())));
    assert_eq!(made, 0);
}

#[test]
fn a_view_that_no_longer_declares_retained_contents_is_refused() {
    let mut rig = Rig::new();
    let (target, history) = (rig.target(), rig.target());
    // The colour pass loads what an earlier submission left in the history target.
    let passes = vec![
        pass(PassEntry::new(PassSlot::Opaque), COLOR, clear(0.0)),
        pass(
            PassEntry::new(PassSlot::TransparentWater),
            HISTORY,
            AttachmentLoad::Load,
        ),
    ];
    let retained = [
        AttachmentView::new(COLOR, &target).unwrap(),
        AttachmentView::new(HISTORY, &history)
            .unwrap()
            .with_retained_contents(),
    ];
    assert_eq!(rig.encode(&passes, &retained), Ok(()));
    let made = admissions(|| assert_eq!(rig.encode(&passes, &retained), Ok(())));
    assert_eq!(made, 0);
    let undeclared = [
        AttachmentView::new(COLOR, &target).unwrap(),
        AttachmentView::new(HISTORY, &history).unwrap(),
    ];
    assert_eq!(
        rig.encode(&passes, &undeclared),
        Err(FrameError::MissingProducer(HISTORY))
    );
}

#[test]
fn a_plan_admitted_without_stock_orders_is_checked_for_them_when_frozen() {
    let mut rig = Rig::new();
    let (target, ids) = (rig.target(), rig.target());
    let views = [
        AttachmentView::new(COLOR, &target).unwrap(),
        AttachmentView::new(IDS, &ids).unwrap(),
    ];
    let contours = pass(PassEntry::new(PassSlot::ContourIds), IDS, clear(0.0));
    let opaque = pass(PassEntry::new(PassSlot::Opaque), COLOR, clear(0.0));
    // Contours listed before the Opaque entry they must follow.
    let early = vec![contours.clone(), opaque.clone()];
    assert_eq!(rig.frame(&early, &views, false), Ok(()));
    assert_eq!(
        rig.frame(&early, &views, true),
        Err(FrameError::StockOrder {
            pass: contours.entry(),
            needs: opaque.entry(),
        })
    );
    // A plan admitted with the stock orders also passes the contract checks alone.
    let ordered = vec![opaque, contours];
    assert_eq!(rig.frame(&ordered, &views, true), Ok(()));
    let made = admissions(|| assert_eq!(rig.frame(&ordered, &views, false), Ok(())));
    assert_eq!(made, 0);
}

#[test]
fn plans_not_encoded_for_a_while_and_plans_beyond_the_limit_are_checked_again() {
    let mut rig = Rig::new();
    let target = rig.target();
    let views = [AttachmentView::new(COLOR, &target).unwrap()];
    let first = clearing(0.0);
    assert_eq!(rig.encode(&first, &views), Ok(()));
    let other = clearing(1.0);
    for _ in 0..IDLE_ADMISSIONS {
        assert_eq!(rig.encode(&other, &views), Ok(()));
    }
    let made = admissions(|| assert_eq!(rig.encode(&first, &views), Ok(())));
    assert_eq!(made, 1, "an idle plan is forgotten");

    // Clear values strictly between the two plans above, so each of these plans is new.
    let kept = u32::try_from(KEPT).unwrap();
    let plans: Vec<_> = (1..=kept + 1)
        .map(|index| clearing(f64::from(index) / f64::from(kept + 2)))
        .collect();
    let made = admissions(|| {
        for plan in &plans {
            assert_eq!(rig.encode(plan, &views), Ok(()));
        }
    });
    assert_eq!(made, KEPT + 1);
    // The latest `KEPT` plans are kept; the oldest is checked again.
    let made = admissions(|| {
        for plan in plans[1..].iter().rev() {
            assert_eq!(rig.encode(plan, &views), Ok(()));
        }
    });
    assert_eq!(made, 0);
    let made = admissions(|| assert_eq!(rig.encode(&plans[0], &views), Ok(())));
    assert_eq!(made, 1);
}

#[test]
fn resizing_the_chain_forgets_admitted_plans() {
    let mut rig = Rig::new();
    let target = rig.target();
    let views = [AttachmentView::new(COLOR, &target).unwrap()];
    let passes = clearing(0.0);
    assert_eq!(rig.encode(&passes, &views), Ok(()));
    assert!(rig.chain.resize(&rig.device, [16, 16]).unwrap());
    let made = admissions(|| assert_eq!(rig.encode(&passes, &views), Ok(())));
    assert_eq!(made, 1);
}
