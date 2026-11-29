//! Complete forward source assemblies, including their final screen-space and terrain rewrites.

use crate::shader::{ForwardSourceSet, ForwardSources};
use std::collections::BTreeSet;

/// Forward assemblies the final cases cover: 22 stock and SSR assemblies, 14 of which also get a
/// `DepthAwareGather` receiver. A rewrite that stops matching `fn screen_ao(` drops cases here.
const FINAL_FORWARD_CASES: usize = 36;

fn forward_source_cases() -> Vec<(String, ForwardSourceSet)> {
    let stock = ForwardSources::STOCK;
    let mut cases = Vec::new();
    for velocity in [false, true] {
        for ssao in [false, true] {
            let (object, terrain) = if velocity {
                (
                    crate::velocity::object_source(stock.object),
                    crate::velocity::terrain_source(stock.terrain),
                )
            } else {
                (stock.object.to_owned(), stock.terrain.to_owned())
            };
            let sources = if ssao {
                ForwardSourceSet {
                    object: crate::ssao::ambient_source(&object),
                    terrain: crate::ssao::ambient_source(&terrain),
                }
            } else {
                ForwardSourceSet { object, terrain }
            };
            cases.push((format!("ordinary velocity={velocity} ssao={ssao}"), sources));
        }
    }
    for ssao in [false, true] {
        for reflection in [false, true] {
            for velocity in [false, true] {
                cases.push((
                    format!("receiver ssao={ssao} reflection={reflection} velocity={velocity}"),
                    crate::shadows::receiver_sources(ssao, reflection, velocity),
                ));
            }
        }
    }
    for shadowed in [false, true] {
        let stock = crate::shadows::capture_sources(shadowed);
        for velocity in [false, true] {
            for application_ao in [false, true] {
                cases.push((
                    format!("ssr shadowed={shadowed} velocity={velocity} application_ao={application_ao}"),
                    crate::ssr::forward::velocity_sources(stock, velocity, application_ao),
                ));
            }
        }
    }
    cases
}

fn final_forward_sources() -> Vec<(String, [String; 6])> {
    use worldrunner_render_plan::SceneSsaoReceiver::{DepthAwareGather, Nearest};
    let mut cases = Vec::new();
    for (label, ForwardSourceSet { object, terrain }) in forward_source_cases() {
        let receivers: &[_] = if object.contains("fn screen_ao(") {
            &[Nearest, DepthAwareGather]
        } else {
            &[Nearest]
        };
        for &receiver in receivers {
            let object = crate::ssao::receiver::source(&object, receiver);
            let terrain = crate::ssao::receiver::source(&terrain, receiver);
            let [plain, cached, layered, layered_cached] =
                crate::terrain::program::source::test_sources(&terrain);
            cases.push((
                format!("{label} receiver={receiver:?}"),
                [object, terrain, plain, cached, layered, layered_cached],
            ));
        }
    }
    cases
}

#[test]
fn final_forward_assemblies_validate_and_expose_their_entry_points() {
    let object = super::entry_points("stock object", crate::shader::ENVIRONMENT_WGSL);
    let terrain = super::entry_points("stock terrain", crate::shader::TERRAIN_WGSL);
    let expected: [&BTreeSet<String>; 6] =
        [&object, &terrain, &terrain, &terrain, &terrain, &terrain];
    let cases = final_forward_sources();
    assert_eq!(cases.len(), FINAL_FORWARD_CASES);
    super::check_in_parallel(&cases, |(label, sources)| {
        for (index, (source, required)) in sources.iter().zip(expected).enumerate() {
            super::assert_exposes(&format!("{label} source={index}"), source, required);
        }
    });
}

#[test]
fn unlit_quad_assemblies_validate_and_expose_their_entry_points() {
    let required = ["Vertex:vs_unlit", "Fragment:fs_unlit"]
        .map(str::to_owned)
        .into();
    let cases = final_forward_sources();
    assert_eq!(cases.len(), FINAL_FORWARD_CASES);
    super::check_in_parallel(&cases, |(label, sources)| {
        let source = crate::renderer::unlit_source(&sources[0]);
        super::assert_exposes(&format!("{label} unpaired quad source"), &source, &required);
    });
}
