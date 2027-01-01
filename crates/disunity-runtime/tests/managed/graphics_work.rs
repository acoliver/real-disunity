use super::{
    Outcome, Sink, View,
    properties::{self, Reference},
    text,
};
use worldrunner_world_simulation::{
    ComponentHandle,
    graphics::{DrawBatch, DrawTopology, OffscreenWork, RendererListDesc, WorldRenderTexture},
};

// A row borrows its slices only during the callback. These are test observations, not ABI exports.
macro_rules! row {
    ($name:ident { $($field:ident: $ty:ty),* $(,)? }) => {
        #[repr(C)]
        struct $name { $($field: $ty),* }
    };
}
row!(Camera {
    slot: u32,
    generation: u32
});
impl From<ComponentHandle> for Camera {
    fn from(camera: ComponentHandle) -> Self {
        let (_, slot, generation) = camera.identity_parts();
        Self { slot, generation }
    }
}
row!(CameraRender {
    camera: Camera,
    target: u64
});
row!(Blit {
    source: Reference,
    target: Reference,
    material: u64,
    pass: i32
});
row!(Copy {
    source: Reference,
    target: Reference,
    source_element: u32,
    source_mip: u32,
    target_element: u32,
    target_mip: u32
});
row!(Dispatch {
    shader: u64,
    kernel: u32,
    groups: [u32; 3]
});
row!(Targets { colors: View<Reference>, depth: Reference, mip: u32, face: i32, slice: i32 });
row!(Clear {
    value: [f32; 4],
    depth: f32,
    stencil: u32,
    flags: u32
});
row!(Keyword { name: View<u8>, enabled: u32 });
row!(Allocate {
    id: i32,
    width: u32,
    height: u32,
    format: u32,
    depth: u32,
    mips: u32,
    srgb: u32,
    dimension: u32,
    volume: u32,
    auto_mips: u32,
    wraps: [u32; 3],
    filter: u32,
    aniso: u32,
    bias: f32
});
row!(Cull { id: u64, camera: Camera, planes: View<[f32; 4]>, mask: u32, options: u32 });
row!(Matrices {
    view: [f32; 16],
    projection: [f32; 16]
});
row!(Sky {
    mesh: u64,
    material: u64,
    matrices: Matrices,
    has_view: u32,
    has_projection: u32
});
row!(Setup { camera: Camera, matrices: Matrices, target: Reference, colors: View<u64>, depth: u64, has_buffers: u32, bind: u32 });
row!(ReadPixels {
    request: u64,
    texture: u64,
    x: u32,
    y: u32,
    width: u32,
    height: u32
});
row!(DrawList { id: u64, cull: u64, tags: View<View<u8>>, material: u64, queue_min: i32, queue_max: i32, layers: u32, rendering_layers: u32, sorting: u32, per_object: u32, pass: i32 });
row!(ShadowList { id: u64, cull: u64, planes: View<[f32; 4]>, sphere: [f32; 4], light: i32, filter: u32, projection: u32, layer_test: u32, light_rendering_layers: u32 });
row!(Mesh {
    mesh: u64,
    material: u64,
    matrix: [f32; 16],
    submesh: u32,
    pass: i32,
    instances: u32,
    has_block: u32
});
row!(MeshIndirect {
    mesh: u64,
    material: u64,
    matrix: [f32; 16],
    submesh: u32,
    pass: i32,
    args: u64,
    offset: u64,
    has_block: u32
});
row!(Procedural {
    material: u64,
    matrix: [f32; 16],
    pass: i32,
    topology: u32,
    vertices: u32,
    instances: u32
});
row!(Batch { mesh: u64, material: u64, buffer: u64, offset: u64, size: u64, list: u64, metadata: View<Metadata>, visible: View<u32>, tags: View<View<u8>>, submesh: u32, pass: i32, layer: u32, split: u32, flags: u32 });
row!(Metadata { name: View<u8>, value: u32 });

pub(super) fn emit(sink: &Sink, work: &OffscreenWork, layers: Option<&[u32]>) -> Outcome {
    use OffscreenWork::*;
    match work {
        CameraRender { camera, target } => sink.emit(
            0,
            &self::CameraRender {
                camera: (*camera).into(),
                target: target.to_bits(),
            },
        ),
        Blit {
            source,
            target,
            material,
            pass,
        } => sink.emit(
            1,
            &self::Blit {
                source: source.into(),
                target: target.into(),
                material: material.map_or(0, |id| id.to_bits()),
                pass: *pass,
            },
        ),
        CopyTexture {
            source,
            target,
            source_element,
            source_mip,
            target_element,
            target_mip,
        } => sink.emit(
            2,
            &self::Copy {
                source: source.into(),
                target: target.into(),
                source_element: *source_element,
                source_mip: *source_mip,
                target_element: *target_element,
                target_mip: *target_mip,
            },
        ),
        Dispatch {
            shader,
            kernel,
            groups,
            bindings,
        } => {
            sink.emit(
                3,
                &self::Dispatch {
                    shader: shader.to_bits(),
                    kernel: *kernel,
                    groups: *groups,
                },
            )?;
            properties::all(sink, &bindings.properties)?;
            for (name, id) in &bindings.buffers {
                properties::buffer(sink, name, id.to_bits())?;
            }
            Ok(())
        }
        ReadPixels {
            request,
            texture,
            x,
            y,
            width,
            height,
        } => sink.emit(
            12,
            &self::ReadPixels {
                request: *request,
                texture: texture.to_bits(),
                x: *x,
                y: *y,
                width: *width,
                height: *height,
            },
        ),
        _ => emit_command(sink, work),
    }?;
    if let Some(layers) = layers {
        sink.emit(104, &View::from(layers))?;
    }
    Ok(())
}

fn emit_command(sink: &Sink, work: &OffscreenWork) -> Outcome {
    use OffscreenWork::*;
    match work {
        SetRenderTarget {
            color,
            depth,
            mip,
            face,
            slice,
        } => {
            let colors: Vec<Reference> = color.iter().map(Reference::from).collect();
            let depth = depth.as_ref().map_or(
                Reference {
                    kind: u32::MAX,
                    id: 0,
                },
                Reference::from,
            );
            sink.emit(
                4,
                &Targets {
                    colors: colors.as_slice().into(),
                    depth,
                    mip: *mip,
                    face: *face,
                    slice: *slice,
                },
            )
        }
        ClearRenderTarget {
            color,
            depth,
            stencil,
            value,
            depth_value,
            stencil_value,
        } => sink.emit(
            5,
            &Clear {
                value: *value,
                depth: *depth_value,
                stencil: *stencil_value,
                flags: u32::from(*color) | u32::from(*depth) << 1 | u32::from(*stencil) << 2,
            },
        ),
        SetGlobal(value) => {
            sink.emit(6, &())?;
            properties::single(sink, value)
        }
        SetGlobalKeyword { name, enabled } => sink.emit(
            7,
            &Keyword {
                name: text(name),
                enabled: u32::from(*enabled),
            },
        ),
        AllocateTemporary { name_id, desc } => allocate(sink, *name_id, desc),
        ReleaseTemporary { name_id } => sink.emit(9, name_id),
        DrawUiOverlay => sink.emit(26, &()),
        DrawSkybox {
            mesh,
            material,
            view,
            projection,
        } => sink.emit(
            27,
            &Sky {
                mesh: *mesh,
                material: material.to_bits(),
                matrices: Matrices {
                    view: view.unwrap_or_default(),
                    projection: projection.unwrap_or_default(),
                },
                has_view: u32::from(view.is_some()),
                has_projection: u32::from(projection.is_some()),
            },
        ),
        _ => emit_view_or_draw(sink, work),
    }
}

fn emit_view_or_draw(sink: &Sink, work: &OffscreenWork) -> Outcome {
    use OffscreenWork::*;
    match work {
        Cull {
            id,
            camera,
            culling_mask,
            planes,
            options,
        } => sink.emit(
            10,
            &self::Cull {
                id: *id,
                camera: (*camera).into(),
                planes: planes.as_slice().into(),
                mask: *culling_mask,
                options: *options,
            },
        ),
        SetupCamera {
            camera,
            view,
            projection,
            target,
            buffers,
            bind_targets,
        } => {
            let colors: Vec<_> = buffers
                .iter()
                .flat_map(|b| b.colors())
                .map(|id| id.to_bits())
                .collect();
            let depth = buffers
                .as_ref()
                .and_then(|b| b.depth())
                .map_or(0, |id| id.to_bits());
            sink.emit(
                11,
                &Setup {
                    camera: (*camera).into(),
                    matrices: Matrices {
                        view: *view,
                        projection: *projection,
                    },
                    target: target.into(),
                    colors: colors.as_slice().into(),
                    depth,
                    has_buffers: u32::from(buffers.is_some()),
                    bind: u32::from(*bind_targets),
                },
            )
        }
        CreateRendererList { id, desc } => renderer_list(sink, *id, desc),
        DrawRendererList { list } => sink.emit(14, list),
        _ => emit_draw(sink, work),
    }
}

fn emit_draw(sink: &Sink, work: &OffscreenWork) -> Outcome {
    use OffscreenWork::*;
    match work {
        SetViewProjection { view, projection } => sink.emit(
            15,
            &Matrices {
                view: *view,
                projection: *projection,
            },
        ),
        DrawMesh {
            mesh,
            matrix,
            material,
            submesh,
            pass,
            block,
            instances,
        } => {
            sink.emit(
                16,
                &Mesh {
                    mesh: *mesh,
                    material: material.to_bits(),
                    matrix: *matrix,
                    submesh: *submesh,
                    pass: *pass,
                    instances: *instances,
                    has_block: u32::from(block.is_some()),
                },
            )?;
            if let Some(block) = block {
                properties::all(sink, block)?;
            }
            Ok(())
        }
        DrawMeshIndirect {
            mesh,
            matrix,
            material,
            submesh,
            pass,
            block,
            args,
            offset,
        } => {
            sink.emit(
                25,
                &MeshIndirect {
                    mesh: *mesh,
                    material: material.to_bits(),
                    matrix: *matrix,
                    submesh: *submesh,
                    pass: *pass,
                    args: args.to_bits(),
                    offset: *offset,
                    has_block: u32::from(block.is_some()),
                },
            )?;
            if let Some(block) = block {
                properties::all(sink, block)?;
            }
            Ok(())
        }
        DrawProcedural {
            matrix,
            material,
            pass,
            topology,
            vertex_count,
            instance_count,
        } => sink.emit(
            17,
            &Procedural {
                matrix: *matrix,
                material: material.to_bits(),
                pass: *pass,
                topology: match topology {
                    DrawTopology::TriangleList => 0,
                    DrawTopology::LineList => 1,
                },
                vertices: *vertex_count,
                instances: *instance_count,
            },
        ),
        SetViewport { rect } => sink.emit(18, rect),
        GenerateMips { texture } => sink.emit(19, &texture.to_bits()),
        EnableScissor { rect } => sink.emit(20, rect),
        DisableScissor => sink.emit(21, &()),
        SetDepthBias { bias, slope_bias } => sink.emit(22, &[*bias, *slope_bias]),
        DrawMeshBatch {
            mesh,
            material,
            submesh,
            pass,
            batch,
        } => batch_row(sink, *mesh, material.to_bits(), *submesh, *pass, batch),
        unexpected => Err(format!("no managed test observation for {unexpected:?}")),
    }
}

fn allocate(sink: &Sink, id: i32, desc: &WorldRenderTexture) -> Outcome {
    let s = &desc.sampler;
    sink.emit(
        8,
        &Allocate {
            id,
            width: desc.width,
            height: desc.height,
            format: desc.format,
            depth: desc.depth_bits,
            mips: desc.mip_count,
            srgb: u32::from(desc.srgb),
            dimension: desc.dimension,
            volume: desc.volume_depth,
            auto_mips: u32::from(desc.auto_generate_mips),
            wraps: [s.wrap_u, s.wrap_v, s.wrap_w],
            filter: s.filter,
            aniso: s.aniso_level,
            bias: s.mip_bias,
        },
    )
}

fn renderer_list(sink: &Sink, id: u64, desc: &RendererListDesc) -> Outcome {
    match desc {
        RendererListDesc::Draw {
            cull,
            pass_tags,
            queue_min,
            queue_max,
            layer_mask,
            rendering_layer_mask,
            sorting,
            per_object,
            override_material,
            override_pass,
        } => {
            let tags: Vec<_> = pass_tags.iter().map(|name| text(name)).collect();
            sink.emit(
                13,
                &DrawList {
                    id,
                    cull: *cull,
                    tags: tags.as_slice().into(),
                    material: override_material.map_or(0, |id| id.to_bits()),
                    queue_min: *queue_min,
                    queue_max: *queue_max,
                    layers: *layer_mask,
                    rendering_layers: *rendering_layer_mask,
                    sorting: *sorting,
                    per_object: *per_object,
                    pass: *override_pass,
                },
            )
        }
        RendererListDesc::Shadow {
            cull,
            light_index,
            planes,
            sphere,
            objects_filter,
            projection,
            light_rendering_layers,
        } => sink.emit(
            24,
            &ShadowList {
                id,
                cull: *cull,
                planes: planes.as_slice().into(),
                sphere: *sphere,
                light: *light_index,
                filter: *objects_filter,
                projection: *projection,
                layer_test: u32::from(light_rendering_layers.is_some()),
                light_rendering_layers: light_rendering_layers.unwrap_or_default(),
            },
        ),
    }
}

fn batch_row(
    sink: &Sink,
    mesh: u64,
    material: u64,
    submesh: u32,
    pass: i32,
    batch: &DrawBatch,
) -> Outcome {
    let tags: Vec<_> = batch.pass_tags.iter().map(|name| text(name)).collect();
    let metadata: Vec<_> = batch
        .metadata
        .iter()
        .map(|(name, value)| Metadata {
            name: text(name),
            value: *value,
        })
        .collect();
    sink.emit(
        23,
        &Batch {
            mesh,
            material,
            buffer: batch.buffer.to_bits(),
            offset: batch.offset,
            size: batch.size,
            list: batch.list,
            metadata: metadata.as_slice().into(),
            visible: batch.visible.as_slice().into(),
            tags: tags.as_slice().into(),
            submesh,
            pass,
            layer: batch.layer,
            split: batch.split_visibility_mask,
            flags: batch.flags,
        },
    )
}
