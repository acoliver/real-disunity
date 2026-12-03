use worldrunner_render_post::AttachmentLoad;
use worldrunner_render_post::contracts::{
    AccessMode, AllocationKey, CheckedDraw, CheckedView, ColorAttachment, CompiledOperations,
    RasterId, RasterPass, ResourceUse, TextureCopy, TextureRange, TypedOperation, TypedWork,
    UseKind,
};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cell {
    allocation: AllocationKey,
    native: wgpu::Texture,
    range: TextureRange,
    version: u32,
    format: wgpu::TextureFormat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Load {
    Load,
    Clear([u64; 4]),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Color {
    cell: Cell,
    before: Option<u32>,
    load: Load,
    store: wgpu::StoreOp,
    resolve: Option<Cell>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CopyPath {
    source: Cell,
    destination: Cell,
    origins: [[u32; 2]; 2],
    extent: [[u32; 2]; 2],
    before: [Option<u32>; 2],
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Payload {
    Copy(Box<CopyPath>),
    Colors {
        slots: Vec<Option<Color>>,
        masks: Vec<Vec<Option<wgpu::ColorWrites>>>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    index: usize,
    id: RasterId,
    payload: Payload,
}

pub(super) struct TerminalPath {
    screen: CheckedView,
    path: Vec<Entry>,
}

impl TerminalPath {
    pub(super) fn freeze(
        screen: CheckedView,
        operations: &[TypedOperation],
    ) -> Result<Self, String> {
        if !single_screen_cell(&screen) || screen.range().aspect != wgpu::TextureAspect::All {
            return Err("terminal screen is not one mip-zero color cell".into());
        }
        let path = ancestry(&screen, operations, |index| {
            writer_views(&operations[index])
        })?;
        let entries = path
            .into_iter()
            .map(|index| entry(index, &operations[index]))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            screen,
            path: entries,
        })
    }

    pub(super) fn verify(
        &self,
        admitted_prefix: &[TypedOperation],
        compiled: &CompiledOperations,
        original_to_admitted: &[usize],
    ) -> Result<(), String> {
        let indexes = ancestry(&self.screen, admitted_prefix, |index| {
            compiled
                .operation_accesses(index)
                .into_iter()
                .flat_map(|(textures, _)| textures)
                .filter(|usage| usage.access != AccessMode::Read)
                .map(|usage| &usage.view)
                .collect()
        })?;
        let admitted = indexes
            .into_iter()
            .map(|index| entry(index, &admitted_prefix[index]))
            .collect::<Result<Vec<_>, _>>()?;
        if admitted.len() != self.path.len() {
            return Err("admitted terminal writer path changed".into());
        }
        for (actual, expected) in admitted.iter().zip(&self.path) {
            if original_to_admitted.get(expected.index) != Some(&actual.index)
                || actual.id != expected.id
                || actual.payload != expected.payload
                || !compiled_path_rows(compiled, actual.index, &admitted_prefix[actual.index])
            {
                return Err("admitted terminal writer path changed".into());
            }
        }
        Ok(())
    }
}

fn ancestry<'a>(
    screen: &CheckedView,
    operations: &[TypedOperation],
    writers: impl Fn(usize) -> Vec<&'a CheckedView>,
) -> Result<Vec<usize>, String> {
    let mut result = Vec::new();
    let mut target = screen.clone();
    let mut before = operations.len();
    loop {
        let index = latest_writer(&target, before, &writers)?;
        let operation = &operations[index];
        match &operation.work {
            TypedWork::CopyTexture {
                source,
                destination,
            } => {
                if !same_cell(&target, &destination.view) || !full_copy(source, destination) {
                    return Err("terminal writer requires full-copy ancestry".into());
                }
                result.push(index);
                target = source.view.clone();
                before = index;
            }
            TypedWork::Draws { pass, draws } if clear_resolve_only(&target, pass, draws) => {
                result.push(index);
                return Ok(result);
            }
            TypedWork::Draws { pass, draws } if clear_only(&target, pass, draws) => {
                result.push(index);
                return Ok(result);
            }
            TypedWork::Draws { pass, draws } if pass_through(&target, pass, draws) => {
                let color = pass
                    .colors
                    .iter()
                    .flatten()
                    .find(|color| same_cell(&target, &color.view))
                    .ok_or("terminal pass-through slot disappeared")?;
                let previous = color
                    .before
                    .ok_or("terminal pass-through has no before version")?;
                result.push(index);
                target = find_version_view(&target, operations, index, previous)?;
                before = index;
            }
            _ => return Err("terminal writer has no verified clear/copy ancestry".into()),
        }
    }
}

fn latest_writer<'a>(
    target: &CheckedView,
    before: usize,
    writers: impl Fn(usize) -> Vec<&'a CheckedView>,
) -> Result<usize, String> {
    for index in (0..before).rev() {
        let events = writers(index);
        let mut hits = events.into_iter().filter(|view| overlaps(target, view));
        let Some(writer) = hits.next() else { continue };
        if hits.next().is_some() || !same_cell(target, writer) {
            return Err("terminal writer is ambiguous or does not match the checked cell".into());
        }
        if writer.version() != target.version() {
            return Err("terminal writer version does not match checked cell".into());
        }
        return Ok(index);
    }
    Err("terminal checked cell has no packet-local writer".into())
}

fn find_version_view(
    target: &CheckedView,
    operations: &[TypedOperation],
    before: usize,
    version: u32,
) -> Result<CheckedView, String> {
    for operation in operations[..before].iter().rev() {
        for view in writer_views(operation) {
            if same_cell(target, view) && view.version() == version {
                return Ok(view.clone());
            }
        }
    }
    Err("terminal pass-through before version has no earlier checked view".into())
}

fn pass_through(target: &CheckedView, pass: &RasterPass, draws: &[CheckedDraw]) -> bool {
    pass.colors.iter().enumerate().any(|(slot, color)| {
        let Some(color) = color else { return false };
        same_cell(target, &color.view)
            && color.load == AttachmentLoad::Load
            && color.store == wgpu::StoreOp::Store
            && color
                .before
                .is_some_and(|before| before < color.view.version())
            && color.resolve.is_none()
            && draws.iter().all(|draw| {
                draw.color_write_masks().count() == pass.colors.len()
                    && draw
                        .color_write_masks()
                        .nth(slot)
                        .flatten()
                        .is_some_and(|mask| mask.is_empty())
            })
    })
}

fn compiled_path_rows(
    compiled: &CompiledOperations,
    index: usize,
    operation: &TypedOperation,
) -> bool {
    let Some((textures, _)) = compiled.operation_accesses(index) else {
        return false;
    };
    match &operation.work {
        TypedWork::CopyTexture {
            source,
            destination,
        } => {
            // Full copies derive their dependency rows from the checked views. The authored
            // `before` fields are compared separately as part of the frozen copy payload.
            row_matches(
                textures,
                &source.view,
                UseKind::Copy,
                AccessMode::Read,
                Some(source.view.version()),
                true,
            ) && row_matches(
                textures,
                &destination.view,
                UseKind::Copy,
                AccessMode::Write,
                None,
                true,
            )
        }
        TypedWork::Draws { pass, .. } => pass.colors.iter().flatten().all(|color| {
            let access = if color.load == AttachmentLoad::Load {
                AccessMode::ReadWrite
            } else {
                AccessMode::Write
            };
            row_matches(
                textures,
                &color.view,
                UseKind::Attachment,
                access,
                color.before,
                color.store == wgpu::StoreOp::Store,
            ) && color.resolve.as_ref().is_none_or(|resolve| {
                row_matches(
                    textures,
                    resolve,
                    UseKind::Attachment,
                    AccessMode::Write,
                    None,
                    true,
                )
            })
        }),
        _ => false,
    }
}

fn row_matches(
    rows: &[ResourceUse],
    view: &CheckedView,
    kind: UseKind,
    access: AccessMode,
    before: Option<u32>,
    store: bool,
) -> bool {
    rows.iter()
        .filter(|row| {
            same_cell(&row.view, view)
                && row.view.version() == view.version()
                && (row.kind, row.access, row.before, row.store) == (kind, access, before, store)
        })
        .count()
        == 1
}

fn writer_views(operation: &TypedOperation) -> Vec<&CheckedView> {
    let mut views: Vec<_> = operation
        .textures
        .iter()
        .filter(|usage| usage.access != AccessMode::Read)
        .map(|usage| &usage.view)
        .collect();
    match &operation.work {
        TypedWork::CopyTexture { destination, .. }
        | TypedWork::CopyBufferToTexture { destination, .. } => views.push(&destination.view),
        TypedWork::Resolve { destination, .. } => views.push(destination),
        TypedWork::Draws { pass, .. }
        | TypedWork::Raster(pass)
        | TypedWork::Fullscreen { pass, .. } => {
            raster_views(pass, &mut views);
        }
        _ => {}
    }
    views
}

fn raster_views<'a>(pass: &'a RasterPass, views: &mut Vec<&'a CheckedView>) {
    for color in pass.colors.iter().flatten() {
        views.push(&color.view);
        if let Some(resolve) = &color.resolve {
            views.push(resolve);
        }
    }
    if let Some(depth) = &pass.depth
        && !depth.read_only
    {
        views.push(&depth.view);
    }
    views.extend(
        pass.uses
            .iter()
            .filter(|usage| usage.access != AccessMode::Read)
            .map(|usage| &usage.view),
    );
}

fn clear_only(target: &CheckedView, pass: &RasterPass, draws: &[CheckedDraw]) -> bool {
    draws.is_empty()
        && pass.colors.iter().flatten().any(|color| {
            same_cell(target, &color.view)
                && color.store == wgpu::StoreOp::Store
                && matches!(color.load, AttachmentLoad::ClearColor(_))
                && color.resolve.is_none()
        })
}

fn clear_resolve_only(target: &CheckedView, pass: &RasterPass, draws: &[CheckedDraw]) -> bool {
    if !draws.is_empty() || pass.depth.is_some() || !pass.uses.is_empty() {
        return false;
    }
    let mut colors = pass.colors.iter().flatten();
    let Some(color) = colors.next() else {
        return false;
    };
    colors.next().is_none()
        && matches!(color.load, AttachmentLoad::ClearColor(_))
        && color
            .resolve
            .as_ref()
            .is_some_and(|resolve| same_cell(target, resolve))
        && full_resolve(&color.view, target)
}

fn entry(index: usize, operation: &TypedOperation) -> Result<Entry, String> {
    let payload = match &operation.work {
        TypedWork::CopyTexture {
            source,
            destination,
        } => Payload::Copy(Box::new(CopyPath {
            source: cell(&source.view),
            destination: cell(&destination.view),
            origins: [source.origin, destination.origin],
            extent: [source.extent, destination.extent],
            before: [source.before, destination.before],
        })),
        TypedWork::Draws { pass, draws } => Payload::Colors {
            slots: pass
                .colors
                .iter()
                .map(|slot| slot.as_ref().map(checked_color).transpose())
                .collect::<Result<_, _>>()?,
            masks: draws
                .iter()
                .map(|draw| draw.color_write_masks().collect())
                .collect(),
        },
        _ => return Err("terminal path contains unsupported operation".into()),
    };
    Ok(Entry {
        index,
        id: operation.id,
        payload,
    })
}

fn checked_color(color: &ColorAttachment) -> Result<Color, String> {
    let load = match color.load {
        AttachmentLoad::Load => Load::Load,
        AttachmentLoad::ClearColor(value) => {
            Load::Clear([value.r, value.g, value.b, value.a].map(f64::to_bits))
        }
        AttachmentLoad::ClearDepth(_) => {
            return Err("terminal color path contains depth load".into());
        }
    };
    Ok(Color {
        cell: cell(&color.view),
        before: color.before,
        load,
        store: color.store,
        resolve: color.resolve.as_ref().map(cell),
    })
}

fn cell(view: &CheckedView) -> Cell {
    Cell {
        allocation: view.allocation(),
        native: view.view().texture().clone(),
        range: view.range().clone(),
        version: view.version(),
        format: view.format(),
    }
}

fn overlaps(left: &CheckedView, right: &CheckedView) -> bool {
    left.range().overlaps(right.range())
        && (left.allocation() == right.allocation()
            || left.view().texture() == right.view().texture())
}

fn same_cell(left: &CheckedView, right: &CheckedView) -> bool {
    overlaps(left, right)
        && left.allocation() == right.allocation()
        && left.view().texture() == right.view().texture()
        && left.range() == right.range()
        && left.format().remove_srgb_suffix() == right.format().remove_srgb_suffix()
}

fn single_screen_cell(screen: &CheckedView) -> bool {
    screen.range().mips == (0..1) && screen.range().layers == (0..1)
}

fn full_copy(source: &TextureCopy, destination: &TextureCopy) -> bool {
    full_copy_side(source)
        && full_copy_side(destination)
        && source.extent == destination.extent
        && source.view.format().remove_srgb_suffix()
            == destination.view.format().remove_srgb_suffix()
        && source.view.range().aspect == destination.view.range().aspect
}

fn full_copy_side(copy: &TextureCopy) -> bool {
    let mip = copy.view.range().mips.start;
    let texture = copy.view.view().texture();
    copy.origin == [0, 0]
        && copy.extent
            == [
                (texture.width() >> mip).max(1),
                (texture.height() >> mip).max(1),
            ]
        && copy.view.range().mips.end == mip + 1
        && copy.view.range().layers.end == copy.view.range().layers.start + 1
}

fn full_resolve(source: &CheckedView, destination: &CheckedView) -> bool {
    let source_texture = source.view().texture();
    let destination_texture = destination.view().texture();
    source.range().mips.end == source.range().mips.start + 1
        && source.range().layers.end == source.range().layers.start + 1
        && source_texture.sample_count() > 1
        && destination_texture.sample_count() == 1
        && source.format().remove_srgb_suffix() == destination.format().remove_srgb_suffix()
        && source.range().aspect == destination.range().aspect
        && (source_texture.width() >> source.range().mips.start).max(1)
            == (destination_texture.width() >> destination.range().mips.start).max(1)
        && (source_texture.height() >> source.range().mips.start).max(1)
            == (destination_texture.height() >> destination.range().mips.start).max(1)
}
