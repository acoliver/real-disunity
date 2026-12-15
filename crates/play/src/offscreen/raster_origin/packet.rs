//! Allocation and dependency diagnostics for a requested frame.
use worldrunner_render_post::ProgramImports;
use worldrunner_render_post::contracts::{
    AllocationKey, CompiledOperations, RasterId, ResourceRegistry, TypedWork,
};

#[cfg(test)]
mod tests;

pub(super) fn lines(
    frame: u64,
    imports: ProgramImports<'_>,
    external: Option<&[AllocationKey]>,
) -> Vec<String> {
    let Some(packet) = imports.original_packet else {
        return vec![format!("frame={frame} packet=unavailable")];
    };
    let prefix = format!("frame={frame} admitted packet");
    let mut lines = Vec::new();
    match packet.resource_intervals(imports.registry) {
        Ok(intervals) => {
            lines.push(format!("{prefix} peak={}", intervals.peak_live));
            lines.extend(intervals.allocations.into_iter().map(|(key, span)| {
                format!(
                    "{prefix} allocation={key:?} first={} last={}",
                    span.first, span.last
                )
            }));
        }
        Err(error) => lines.push(format!(
            "{prefix} intervals=unavailable reason=validation error={error}"
        )),
    }
    let graph = packet.dependency_graph();
    for (index, id) in graph.operations.iter().enumerate() {
        lines.push(format!("{prefix} op={index} {}", id_fields(*id)));
    }
    if graph.trailing_reads {
        lines.push(format!(
            "{prefix} trailing-consumer={}",
            graph.operations.len()
        ));
    }
    lines.extend(graph.hazards.into_iter().map(|edge| {
        format!(
            "{prefix} hazard={:?} from={} to={} allocation={:?}",
            edge.kind, edge.from, edge.to, edge.allocation
        )
    }));
    append_unused(&mut lines, &prefix, packet, imports.registry, external);
    lines
}

fn append_unused(
    lines: &mut Vec<String>,
    prefix: &str,
    packet: &CompiledOperations,
    registry: &ResourceRegistry,
    external: Option<&[AllocationKey]>,
) {
    if packet
        .operations()
        .iter()
        .any(|op| matches!(op.work, TypedWork::Raster(_)))
    {
        lines.push(format!("{prefix} unused=unavailable reason=callback"));
        return;
    }
    let Some(external) = external else {
        lines.push(format!("{prefix} unused=unavailable reason=exports"));
        return;
    };
    match packet.unused_outputs(registry, external) {
        Ok(ids) => {
            lines.push(format!("{prefix} unused={}", ids.len()));
            lines.extend(
                ids.into_iter()
                    .map(|id| format!("{prefix} unused-candidate {}", id_fields(id))),
            );
        }
        Err(error) => lines.push(format!(
            "{prefix} unused=unavailable reason=validation error={error}"
        )),
    }
}

fn id_fields(id: RasterId) -> String {
    format!(
        "stage={} level={} occurrence={}",
        id.stage.name, id.stage.level, id.occurrence
    )
}
