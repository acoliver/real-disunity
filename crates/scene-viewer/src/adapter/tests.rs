use super::*;
use crate::{FrameProfile, ToneMap, ViewerError};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn identity() -> AdapterIdentity {
    AdapterIdentity {
        name: "selected adapter".into(),
        class: AdapterClass::Integrated,
        backend: wgpu::Backend::Metal,
        memory: None,
    }
}

pub(super) fn settings() -> FrameSettings {
    FrameSettings {
        shadows: Some(crate::renderer::retained_tests::shadow_settings()),
        frame_profile: FrameProfile::Hdr {
            samples: 4,
            tone_map: ToneMap::Reinhard,
        },
    }
}

#[test]
fn adapter_frame_resolution_applies_settings_once() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let mut options = crate::tests::options();
    options.adapter_callback = Some(AdapterCallback::new(move |selected| {
        assert_eq!(selected, &identity());
        count.fetch_add(1, Ordering::SeqCst);
        Ok(Some(settings()))
    }));
    let options = resolve_options(options).unwrap();
    assert_eq!(options.frame_profile, settings().frame_profile);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn adapter_frame_none_and_absent_callback_preserve_options() {
    for callback in [None, Some(AdapterCallback::new(|_| Ok(None)))] {
        let mut options = crate::tests::options();
        options.adapter_callback = callback;
        let original = format!("{options:?}");
        let options = resolve_options(options).unwrap();
        assert_eq!(format!("{options:?}"), original);
    }
}


#[test]
fn adapter_frame_callback_error_is_typed() {
    let mut options = crate::tests::options();
    options.adapter_callback = Some(AdapterCallback::new(|_| Err("caller rejected".into())));
    assert!(matches!(resolve_options(options),
        Err(ViewerError::Driver(message)) if message == "caller rejected"));
}

fn recipe() -> crate::RetainedCaptureRecipe {
    crate::RetainedCaptureRecipe::new(
        1,
        1,
        crate::CaptureJitter::None,
        false,
        vec![crate::CaptureOutput::SsrConfidence],
        1024 * 1024,
    )
    .unwrap()
}

#[test]
fn adapter_frame_derived_pool_uses_resolved_sample_count() {
    let mut options = crate::tests::options();
    options.size = [64, 32];
    options.capture_pool = crate::CapturePoolPolicy::Derived {
        recipes: vec![recipe()],
        max_extent: options.size,
        headroom_bytes: 0,
        granularity_bytes: 1,
        cap_bytes: None,
    };
    options.adapter_callback = Some(AdapterCallback::new(|_| Ok(Some(settings()))));
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options).unwrap();
    let initial = host.capture_pool_bytes();
    host.render.captures.recipes.insert(0, recipe());
    resolve_host(&mut host).unwrap();
    let expected = host
        .options
        .capture_pool
        .effective_bytes(4, wgpu::TextureFormat::R32Float)
        .unwrap();
    assert!(expected > initial);
    assert_eq!(host.capture_pool_bytes(), expected);
    assert_eq!(host.render.captures.recipes[&0].frame_samples, 4);
}

#[test]
fn adapter_frame_none_preserves_existing_pool() {
    let mut host =
        crate::RetainedHost::new(crate::tests::scene(false), crate::tests::options()).unwrap();
    host.options.adapter_callback = Some(AdapterCallback::new(|_| Ok(None)));
    host.options.capture_pool = crate::CapturePoolPolicy::Fixed(17);
    let before = host.capture_pool_bytes();
    resolve_host(&mut host).unwrap();
    assert_eq!(host.capture_pool_bytes(), before);
}

fn retained_host(profile: FrameProfile) -> crate::RetainedHost {
    let mut options = crate::tests::options();
    options.frame_profile = settings().frame_profile;
    options.adapter_callback = Some(AdapterCallback::new(move |_| {
        Ok(Some(FrameSettings {
            frame_profile: profile,
            ..settings()
        }))
    }));
    crate::RetainedHost::new(crate::tests::scene(false), options).unwrap()
}

fn queue_ssr(host: &mut crate::RetainedHost) {
    let effects = host
        .scene()
        .effects()
        .unwrap()
        .clone()
        .with_ssr(worldrunner_render_plan::SceneSsr::default())
        .unwrap();
    host.apply(crate::RetainedUpdate::Settings(Box::new(effects)))
        .unwrap();
}

fn resolve_host(host: &mut crate::RetainedHost) -> Result<(), ViewerError> {
    host.resolve_initial_content(InitialContext {
        adapter: &identity(),
        surface_extent: host.size(),
        display: None,
        presentable_backends: None,
    })
}

fn resolve_options(options: crate::ViewerOptions) -> Result<crate::ViewerOptions, ViewerError> {
    let mut host = crate::RetainedHost::new(crate::tests::scene(false), options)?;
    resolve_host(&mut host)?;
    Ok(host.options)
}

#[test]
fn adapter_frame_compatible_prequeued_settings_resolve_without_gpu() {
    for profile in [crate::tests::CLAMP, settings().frame_profile] {
        let mut host = retained_host(profile);
        let initial = host.scene().effects().unwrap().clone();
        host.apply(crate::RetainedUpdate::Settings(Box::new(initial)))
            .unwrap();
        queue_ssr(&mut host);
        host.stage_render();
        let queued = host.render.readiness.queue.len();
        resolve_host(&mut host).unwrap();
        assert_eq!(host.options().frame_profile, profile);
        host.stage_render();
        assert_eq!(host.render.readiness.queue.len(), queued);
    }
}
