use super::{Partition, PreparedUi};
use crate::ui::UiLimits;
use crate::ui::contribution::{FrameBudget, TextRow, UiGraphicContribution, graphic_sort_key};
use crate::ui::{UiLayout, contribution::UiRenderPlan, presentation::UiPresentation};
use crate::{ComponentHandle, ObjectHandle, WorldError};
use std::{collections::BTreeMap, sync::Arc};

pub(super) fn assemble(
    partitions: &BTreeMap<ObjectHandle, Partition>,
    viewport: [u32; 2],
    limits: UiLimits,
) -> Result<PreparedUi, WorldError> {
    let mut ordered: Vec<_> = partitions.values().collect();
    ordered.sort_unstable_by_key(|partition| &partition.path);
    let mut plan = UiRenderPlan {
        layout: UiLayout {
            viewport: viewport.into(),
            rects: Vec::new(),
        },
        texts: Vec::new(),
        graphics: Vec::new(),
    };
    let mut legacy = Vec::new();
    let mut text_rows = Vec::new();
    merge_partitions(&ordered, &mut plan, &mut legacy, &mut text_rows)?;
    append_texts(&mut plan, text_rows, limits)?;
    check_graphic_errors(&ordered)?;
    sort_plan(&mut plan);
    sort_legacy(&mut legacy);
    let graphics = legacy.into_iter().map(|row| row.graphic.clone()).collect();
    let presentation = Arc::new(UiPresentation::from_plan(&plan));
    Ok(PreparedUi {
        presentation,
        plan,
        graphics,
    })
}

type BudgetRow<'a> = (ComponentHandle, usize, &'a Result<TextRow, WorldError>);

struct LegacyRow<'a> {
    /// Hierarchy path and preorder, absent when the raw hierarchy has no entry.
    order: Option<(&'a [ObjectHandle], i32)>,
    handle: ComponentHandle,
    graphic: &'a crate::ui::UiGraphic,
}

fn merge_partitions<'a>(
    ordered: &[&'a Partition],
    plan: &mut UiRenderPlan,
    legacy: &mut Vec<LegacyRow<'a>>,
    text_rows: &mut Vec<BudgetRow<'a>>,
) -> Result<(), WorldError> {
    for partition in ordered {
        let Some(layout) = &partition.layout else {
            continue;
        };
        let layout = layout.as_ref().map_err(Clone::clone)?;
        let offset = plan.layout.rects.len();
        plan.layout
            .rects
            .extend(layout.rects.iter().cloned().map(|mut rect| {
                rect.hierarchy_order += offset;
                rect
            }));
        text_rows.extend(
            partition
                .rows
                .texts
                .iter()
                .map(|(handle, row)| (*handle, offset, row)),
        );
        for (_, graphic) in &partition.rows.graphics {
            let mut row = graphic.clone();
            row.hierarchy_order += offset;
            if let Some(mask) = row.pop_of {
                row.pop_of = Some(mask + offset);
            }
            plan.graphics.push(row);
        }
        for (handle, row) in &partition.rows.graphics {
            if row.pop_of.is_some() {
                continue;
            }
            let order = partition.legacy_order.then(|| {
                (
                    partition.path.as_slice(),
                    partition.preorder[&row.graphic.object],
                )
            });
            legacy.push(LegacyRow {
                order,
                handle: *handle,
                graphic: &row.graphic,
            });
        }
    }
    Ok(())
}

fn check_graphic_errors(ordered: &[&Partition]) -> Result<(), WorldError> {
    for partition in ordered {
        if let Some(error) = &partition.rows.graphic_error {
            return Err(error.clone());
        }
    }
    Ok(())
}

fn sort_plan(plan: &mut UiRenderPlan) {
    plan.graphics.sort_by_key(graphic_sort_key);
    plan.texts
        .sort_by_key(|row| (row.sorting_layer, row.sorting_order, row.hierarchy_order));
}

fn sort_legacy(legacy: &mut [LegacyRow<'_>]) {
    // Missing raw hierarchy entries sort last and tie by component slot, not by rectangle.
    legacy.sort_unstable_by(|a, b| match (&a.order, &b.order) {
        (Some(left), Some(right)) => left.cmp(right).then(a.handle.cmp(&b.handle)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => a.handle.cmp(&b.handle),
    });
}

fn append_texts(
    plan: &mut UiRenderPlan,
    mut rows: Vec<BudgetRow<'_>>,
    limits: UiLimits,
) -> Result<(), WorldError> {
    rows.sort_unstable_by_key(|(handle, _, _)| *handle);
    let mut budget = FrameBudget::default();
    for (_, offset, row) in rows {
        let row = row.as_ref().map_err(Clone::clone)?;
        budget.add(row.glyphs, row.pixels, limits)?;
        let mut text = row.text.clone();
        text.hierarchy_order += offset;
        plan.texts.push(text);
        plan.graphics.extend(row.underlines.iter().cloned().map(
            |mut graphic: UiGraphicContribution| {
                graphic.hierarchy_order += offset;
                graphic
            },
        ));
    }
    Ok(())
}
