use crate::{ContourComposite, PostChain, PostError, StageFactory, StageSet};
use worldrunner_render_plan::SceneContours;

impl<F: StageFactory> PostChain<F> {
    /// Atomically replace only the admitted slot's schedule. No mask means no contour allocation
    /// or stage. Call on every stock frame, including the transition to empty membership.
    /// Other slots and queue-ordered temporal/exposure history remain unchanged.
    pub fn set_contours(
        &mut self,
        device: &wgpu::Device,
        mask: Option<&wgpu::Texture>,
        table: &SceneContours,
    ) -> Result<(), PostError> {
        let slot = self.frame_slot;
        if unchanged(self.contours[slot].as_ref(), mask, table) {
            return Ok(());
        }
        let contour = mask
            .map(|mask| ContourComposite::new(device, &self.census, mask, table))
            .transpose()?;
        // A factory with no slot-dependent effects normally shares one schedule. Once a mask
        // activates, keep separate schedules so another admitted slot can remain contour-free.
        let built = if self.configured.len() == 1 {
            (0..3)
                .map(|other| {
                    self.build_contour_slot(
                        device,
                        other,
                        if other == slot {
                            contour.as_ref()
                        } else {
                            None
                        },
                    )
                })
                .collect::<Result<Vec<_>, _>>()
        } else {
            self.build_contour_slot(device, slot, contour.as_ref())
                .map(|set| vec![set])
        };
        self.factory.settle_build(built.is_ok());
        let sets = built?;
        if sets.len() == 3 {
            self.configured = sets;
        } else {
            let mut replacement = sets.into_iter();
            self.configured[slot] = replacement.next().ok_or(PostError::UnsupportedProfile(
                "contour build produced no slot replacement",
            ))?;
        }
        self.contours[slot] = contour;
        Ok(())
    }

    fn build_contour_slot(
        &self,
        device: &wgpu::Device,
        slot: usize,
        contour: Option<&ContourComposite>,
    ) -> Result<StageSet, PostError> {
        let mut set = if let Some(contour) = contour {
            self.factory.build_contours(
                device,
                &self.census,
                &self.targets,
                &self.persistent,
                slot,
                contour,
            )?
        } else {
            self.factory.build_for_slot(
                device,
                &self.census,
                &self.targets,
                &self.persistent,
                slot,
            )?
        };
        set.validate(device)?;
        for stage in &mut set.stages {
            stage.label = stage.id.diagnostic_label();
        }
        Ok(set)
    }

    pub fn contour_composite(&self) -> Option<&ContourComposite> {
        self.contours[self.frame_slot].as_ref()
    }
}

fn unchanged(
    retained: Option<&ContourComposite>,
    mask: Option<&wgpu::Texture>,
    table: &SceneContours,
) -> bool {
    match (retained, mask) {
        (None, None) => true,
        (Some(retained), Some(mask)) => retained.matches(mask, table),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    fn contour_fixture(
        device: &wgpu::Device,
        resolve: crate::PostResolve,
    ) -> (crate::PostChain<crate::ToneMapOutput>, wgpu::Texture) {
        let settings = crate::HdrPostSettings {
            resolve,
            adaptive: Some(super::super::post_effect_tests::adaptive()),
            sharpen: Some(crate::CasSettings { sharpness: 0.5 }),
            ..Default::default()
        };
        let chain = super::super::post_effect_tests::chain(device, &settings, [32, 24]);
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: crate::targets::extent([32, 24]),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        (chain, mask)
    }

    fn assert_stage_order(names: &[&str], resolve: crate::PostResolve) {
        let position = |name| names.iter().position(|n| *n == name).unwrap();
        assert!(position("histogram") < position("tone"));
        assert!(position("tone") < position("contour composite"));
        assert!(position("contour composite") < names.len() - 1);
        if resolve.active_fxaa().is_some() {
            assert!(position("contour composite") < position("fxaa"));
        } else {
            assert!(names[..position("tone")].iter().any(|n| n.contains("taa")));
        }
    }

    #[test]
    fn contour_hdr_stage_order_keeps_history_and_metering_upstream() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        for resolve in [
            crate::PostResolve::fxaa(0.75, crate::FxaaQuality::default()),
            crate::PostResolve::taa(0.9),
        ] {
            let (mut chain, mask) = contour_fixture(&device, resolve);
            let plain: Vec<_> = chain.configured[0]
                .stages
                .iter()
                .map(|s| s.id.name)
                .collect();
            assert!(!plain.contains(&"contour composite"));
            let history: Vec<_> = chain.configured[0]
                .resources
                .textures
                .iter()
                .filter(|texture| {
                    chain.configured[1]
                        .resources
                        .textures
                        .iter()
                        .any(|t| t.resource() == texture.resource())
                })
                .cloned()
                .collect();
            if resolve.active_taa().is_some() {
                assert!(!history.is_empty());
            }
            chain
                .set_contours(
                    &device,
                    Some(&mask),
                    &worldrunner_render_plan::SceneContours::default(),
                )
                .unwrap();
            assert!(history.iter().all(|texture| {
                chain.configured[0]
                    .resources
                    .textures
                    .iter()
                    .any(|t| t.resource() == texture.resource())
            }));
            let names: Vec<_> = chain.configured[0]
                .stages
                .iter()
                .map(|s| s.id.name)
                .collect();
            assert_stage_order(&names, resolve);
            chain
                .set_contours(
                    &device,
                    None,
                    &worldrunner_render_plan::SceneContours::default(),
                )
                .unwrap();
            assert!(history.iter().all(|texture| {
                chain.configured[0]
                    .resources
                    .textures
                    .iter()
                    .any(|t| t.resource() == texture.resource())
            }));
            let restored: Vec<_> = chain.configured[0]
                .stages
                .iter()
                .map(|s| s.id.name)
                .collect();
            assert_eq!(restored, plain);
        }
    }

    #[test]
    fn contour_stage_lifecycle_is_slot_local_and_active_to_empty_releases_resources() {
        let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
        let factory = crate::ToneMapOutput::new(
            wgpu::TextureFormat::Rgba8UnormSrgb,
            1.0,
            crate::ToneMap::Reinhard,
        )
        .unwrap();
        let config = crate::FrameConfig::new([32, 24], wgpu::TextureFormat::Rgba16Float, 1);
        let mut chain = crate::PostChain::new(
            &device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            config,
            crate::Resources::default(),
            factory,
            crate::SceneDepth::Independent,
        )
        .unwrap();
        let table = worldrunner_render_plan::SceneContours::default();
        chain.set_contours(&device, None, &table).unwrap();
        assert_eq!(chain.configured.len(), 1);
        assert!(chain.configured[0].resources.textures.is_empty());
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: crate::targets::extent([32, 24]),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        chain.select_frame_slot(1);
        chain.set_contours(&device, Some(&mask), &table).unwrap();
        assert!(chain.contour_composite().is_some());
        assert_eq!(
            chain.configured[1].stages.last().unwrap().id.name,
            "contour composite"
        );
        let names: Vec<_> = chain.configured[1]
            .stages
            .iter()
            .map(|s| s.id.name)
            .collect();
        assert_eq!(names, ["tone", "contour composite"]);
        assert_eq!(chain.configured[1].resources.textures.len(), 1);
        let input = &chain.configured[1].resources.textures[0];
        assert_eq!([input.width(), input.height()], [32, 24]);
        assert_eq!(input.format(), wgpu::TextureFormat::Rgba32Float);
        assert!(chain.configured[0].resources.textures.is_empty());
        assert_eq!(chain.configured[0].stages.len(), 1);
        chain.set_contours(&device, None, &table).unwrap();
        assert!(chain.contour_composite().is_none());
        assert!(chain.configured[1].resources.textures.is_empty());
        assert_eq!(chain.configured[1].stages.len(), 1);
        assert!(chain.contours.iter().all(Option::is_none));
    }

    #[test]
    fn census_contour_buffers_count_once_across_composite_and_stages() {
        use worldrunner_render_gpu::census::{MemoryCensus, ResourceClass};
        let (device, queue) = crate::gpu_tests::gpu();
        let census = MemoryCensus::new();
        let factory = crate::ToneMapOutput::new(
            wgpu::TextureFormat::Rgba8UnormSrgb,
            1.0,
            crate::ToneMap::Reinhard,
        )
        .unwrap();
        let config = crate::FrameConfig::new([32, 24], wgpu::TextureFormat::Rgba16Float, 1);
        let mut chain = crate::PostChain::new(
            &device,
            &census,
            config,
            crate::Resources::default(),
            factory,
            crate::SceneDepth::Independent,
        )
        .unwrap();
        let before = census.snapshot().get(ResourceClass::Uniform);
        let mask = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: crate::targets::extent([32, 24]),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        let table = worldrunner_render_plan::SceneContours::default();
        chain.set_contours(&device, Some(&mask), &table).unwrap();
        // The composite's two buffers count once. The stage set built for
        // the active slot clones the same tracked owners, which share one
        // count per entry, so the total does not grow again.
        let expected = before + 256 * 96 + 32 + 16;
        assert_eq!(
            census.snapshot().get(ResourceClass::Uniform),
            expected,
            "composite buffers plus the 16-byte exposure binding built for the contour stage"
        );
        assert_eq!(
            census
                .snapshot()
                .owners()
                .iter()
                .filter(|(owner, _)| owner == "contour style table")
                .map(|(_, bytes)| *bytes)
                .sum::<u64>(),
            256 * 96
        );
        let authority = crate::test_authority(&queue);
        let mut encoder = authority.begin(&device).unwrap();
        chain
            .contour_composite()
            .unwrap()
            .prepare(&device, &mut encoder, 1, [0.0, 0.0])
            .unwrap();
        chain
            .contour_composite()
            .unwrap()
            .prepare(&device, &mut encoder, 2, [0.0, 0.0])
            .unwrap();
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), expected);
        let prepared = encoder.finish();
        prepared.cancel();
        chain.set_contours(&device, None, &table).unwrap();
        assert_eq!(
            census.snapshot().get(ResourceClass::Uniform),
            before,
            "clearing the slot releases the composite and its stage clones"
        );
        drop(chain);
        assert_eq!(census.snapshot().get(ResourceClass::Uniform), before);
    }

    #[test]
    fn contour_empty_stage_decision_does_not_inspect_configured_styles() {
        let table = worldrunner_render_plan::SceneContours::default();
        assert!(super::unchanged(None, None, &table));
        let mut styles = vec![None; 256];
        styles[1] = Some(worldrunner_render_plan::SceneContourStyle::default());
        let configured = worldrunner_render_plan::SceneContours::new([32, 24], styles).unwrap();
        assert!(super::unchanged(None, None, &configured));
    }
}
