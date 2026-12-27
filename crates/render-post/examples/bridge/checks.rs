use super::{id, recipe, texture};
use worldrunner_render_post::contracts::{
    ContractError, ResourceLifetime, ResourceRegistry, Semantic, TextureRange, TypedWork,
};

#[test]
fn negative_contracts() {
    let gpu = worldrunner_render_gpu::test_support::TestGpu::shared(
        &worldrunner_render_gpu::device::DeviceRequirements::default(),
    )
    .unwrap();
    let device = gpu.device;
    let mut registry = ResourceRegistry::default();
    let output = texture(&device, 1);
    let (prefix, suffix, owned) = recipe(&device, &mut registry, &output, false).unwrap();
    assert!(
        registry
            .compile_capture(
                &device,
                &worldrunner_render_gpu::census::MemoryCensus::new(),
                prefix.clone(),
                suffix.clone(),
                &[]
            )
            .is_err()
    );
    check_packet_contracts(&device, &registry, &prefix, &suffix, owned);
    let mut undeclared = prefix.clone();
    if let TypedWork::Draws { pass, .. } = &mut undeclared[1].work {
        std::sync::Arc::make_mut(&mut pass.uses).clear();
    }
    assert!(matches!(
        underlying(
            registry
                .compile_capture(
                    &device,
                    &worldrunner_render_gpu::census::MemoryCensus::new(),
                    undeclared,
                    suffix.clone(),
                    &[owned]
                )
                .err()
                .unwrap()
        ),
        ContractError::Binding(_)
    ));
    let mut stale = suffix.clone();
    if let TypedWork::Draws { pass, .. } = &mut stale[0].work {
        let old = &pass.uses[0].view;
        std::sync::Arc::make_mut(&mut pass.uses)[0] =
            worldrunner_render_post::contracts::ResourceUse::read(
                registry
                    .view(old.allocation(), old.range().clone(), 0)
                    .unwrap(),
                worldrunner_render_post::contracts::UseKind::Sampled,
            );
    }
    assert!(
        registry
            .compile_capture(
                &device,
                &worldrunner_render_gpu::census::MemoryCensus::new(),
                prefix.clone(),
                stale,
                &[owned]
            )
            .is_err()
    );
    check_identity(&device, &mut registry, &output, owned).unwrap();
}
fn check_identity(
    device: &wgpu::Device,
    registry: &mut ResourceRegistry,
    output: &wgpu::Texture,
    owned: worldrunner_render_post::contracts::AllocationKey,
) -> Result<(), ContractError> {
    let key = registry.import(
        &output.clone(),
        ResourceLifetime::PersistentMutable,
        Semantic::LinearColor,
        None,
        &[],
    )?;
    assert_eq!(key, owned);
    assert!(matches!(
        registry.import(
            output,
            ResourceLifetime::ImportedReadOnly,
            Semantic::LinearColor,
            Some(0),
            &[]
        ),
        Err(ContractError::Identity(_))
    ));
    let source = texture(device, 1);
    let key = registry.import(
        &source,
        ResourceLifetime::ImportedReadOnly,
        Semantic::LinearColor,
        Some(0),
        &[],
    )?;
    let target = registry.view(key, TextureRange::single(0, 0, wgpu::TextureAspect::All), 1)?;
    let pass = super::pass("read-only consumer target", target, None);
    let op = worldrunner_render_post::contracts::TypedOperation::new(
        id("read-only consumer target"),
        TypedWork::Draws {
            pass,
            draws: vec![].into(),
        },
    );
    assert!(matches!(
        underlying(refusal(registry.compile_operations(device, vec![op]))),
        ContractError::ReadOnly(_)
    ));
    let old = registry.view(
        owned,
        TextureRange::single(0, 0, wgpu::TextureAspect::All),
        1,
    )?;
    registry.replace(owned, &texture(device, 1))?;
    assert!(matches!(
        registry.check_view(&old),
        Err(ContractError::StaleAllocation(_))
    ));
    Ok(())
}
fn refusal<T>(result: Result<T, ContractError>) -> ContractError {
    match result {
        Ok(_) => panic!("the registry accepted an invalid contract"),
        Err(error) => error,
    }
}
fn underlying(error: ContractError) -> ContractError {
    match error {
        ContractError::Pass { source, .. } => *source,
        error => error,
    }
}

fn check_packet_contracts(
    device: &wgpu::Device,
    registry: &ResourceRegistry,
    prefix: &[worldrunner_render_post::contracts::TypedOperation],
    suffix: &[worldrunner_render_post::contracts::TypedOperation],
    owned: worldrunner_render_post::contracts::AllocationKey,
) {
    let mut many = prefix.to_vec();
    if let TypedWork::Draws { draws, .. } = &mut many[1].work {
        let stock = draws[0].clone();
        for _ in 0..8 {
            std::sync::Arc::make_mut(draws).insert(0, stock.clone());
        }
    }
    assert!(
        registry
            .compile_capture(
                device,
                &worldrunner_render_gpu::census::MemoryCensus::new(),
                many,
                suffix.to_vec(),
                &[owned]
            )
            .is_ok()
    );
    let mut mismatch = prefix.to_vec();
    if let TypedWork::Draws { pass, .. } = &mut mismatch[1].work {
        let Some(color) = std::sync::Arc::make_mut(&mut pass.colors)[0].as_mut() else {
            panic!("the mixed pass has a color attachment");
        };
        let Some(resolved) = color.resolve.take() else {
            panic!("the mixed pass resolves");
        };
        color.view = resolved;
    }
    assert!(matches!(
        underlying(refusal(registry.compile_capture(
            device,
            &worldrunner_render_gpu::census::MemoryCensus::new(),
            mismatch,
            suffix.to_vec(),
            &[owned]
        ))),
        ContractError::Pipeline
    ));
}
