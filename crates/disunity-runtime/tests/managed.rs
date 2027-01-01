use std::path::{Path, PathBuf};
use std::process::Command;
use worldrunner_disunity_runtime::{
    DisunityHost, GpuFlush, HostError, ManagedHostConfig, StoredAssetReader,
};
use worldrunner_world_simulation::graphics::{OffscreenWork, TargetRef, TextureRef};
use worldrunner_world_simulation::ui::UiTexture;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn run(command: &mut Command) {
    let output = command
        .output()
        .expect("verification tool must be installed");
    assert!(
        output.status.success(),
        "{command:?}:\n{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    println!("{}", String::from_utf8_lossy(&output.stdout));
}

#[test]
fn missing_explicit_artifacts_fail_without_claiming_the_runtime() {
    let config = ManagedHostConfig {
        runtime_config: workspace().join("missing-runtime-config"),
        assembly: workspace().join("missing-managed-assembly"),
        bridge_type: "PortableFixture.NativeBridge, PortableFixture".into(),
    };
    for _ in 0..2 {
        assert!(matches!(
            DisunityHost::boot(&config),
            Err(HostError::ManagedArtifactsMissing(_))
        ));
    }
}

/// The parent target's `fixture` child: this test's nested FFI builds and native
/// consumers use it so they never overwrite the unversioned FFI artifacts the
/// outer Cargo run already compiled. A nested `cargo build` in the parent
/// target rewrites `debug/deps/libworldrunner_disunity_ffi.rlib`, which
/// invalidates the `--extern` fingerprints of a later rustdoc run (E0463).
fn fixture_target(root: &Path) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR").map_or_else(
        || root.join("target"),
        |dir| {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                dir
            } else {
                root.join(dir)
            }
        },
    );
    target.join("fixture")
}

/// The file name of a native library this workspace builds, on this platform.
fn native_library(crate_name: &str) -> String {
    format!(
        "{}{crate_name}{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    )
}

/// Copies the engine library and its substitute plugin out of `debug` into a directory of their
/// own and returns the engine library's copy. The managed run loads that copy while it builds the
/// Rust console host, which links the engine library in `debug` again; Windows cannot replace a
/// library a process holds open, and the copy keeps the two apart. The substitute sits beside it
/// because the managed side looks for substitutes in the engine library's directory.
fn private_libraries(debug: &Path) -> PathBuf {
    let directory = debug.join("managed-fixture-libraries");
    std::fs::create_dir_all(&directory).expect("create the private library directory");
    for name in ["worldrunner_disunity_ffi", "worldrunner_silent_wwise"] {
        let file = native_library(name);
        std::fs::copy(debug.join(&file), directory.join(&file))
            .unwrap_or_else(|error| panic!("copy {file}: {error}"));
    }
    directory.join(native_library("worldrunner_disunity_ffi"))
}

fn build_fixture(root: &Path) -> ManagedHostConfig {
    let target = fixture_target(root);
    run(
        Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
            .args([
                "build",
                "--locked",
                "--jobs",
                "2",
                "-p",
                "worldrunner-disunity-ffi",
                "-p",
                "worldrunner-silent-wwise",
            ])
            .env("CARGO_TARGET_DIR", &target)
            .current_dir(root),
    );
    let library = private_libraries(&target.join("debug"));
    let dotnet = std::env::var_os("DOTNET_HOST_PATH").unwrap_or_else(|| "dotnet".into());
    // The console build also produces its PortableFixture project reference.
    run(Command::new(&dotnet)
        .args(["build", "--warnaserror"])
        .arg(root.join("csharp/Disunity.Tests/Disunity.Tests.csproj")));
    run(Command::new(&dotnet)
        .arg(root.join("csharp/Disunity.Tests/bin/Debug/net8.0/Disunity.Tests.dll"))
        .arg("--verify-managed-test-catalog"));
    run(Command::new(&dotnet)
        // GraphicsTestHost launches Cargo for managed_console; it must inherit the same target.
        .env("CARGO_TARGET_DIR", &target)
        .arg(root.join("csharp/Disunity.Tests/bin/Debug/net8.0/Disunity.Tests.dll"))
        .arg(library));
    let managed = root.join("csharp/PortableFixture/bin/Debug/net8.0");
    ManagedHostConfig {
        runtime_config: managed.join("PortableFixture.runtimeconfig.json"),
        assembly: managed.join("PortableFixture.dll"),
        bridge_type: "PortableFixture.NativeBridge, PortableFixture".into(),
    }
}

fn assert_triangle(host: &DisunityHost) {
    let mut states = host.export_objects().unwrap();
    states.sort_by(|a, b| a.x.total_cmp(&b.x));
    assert_eq!(states.len(), 3);
    for (state, expected) in states.iter().zip([
        (0.0, 0.0, 0.0, 0),
        (2.0, -3.0, 0.25, 1),
        (4.0, -6.0, 0.5, 2),
    ]) {
        assert!((state.x - expected.0).abs() < f32::EPSILON);
        assert!((state.y - 1.25).abs() < f32::EPSILON);
        assert!((state.z - expected.1).abs() < f32::EPSILON);
        assert!((state.rotation_y_radians - expected.2).abs() < f32::EPSILON);
        assert_eq!(state.material_slot, expected.3);
    }
}

fn assert_lifecycle_soak(host: &mut DisunityHost, fixture: &Path) {
    let mut first_slots = None;
    for cycle in 0..100 {
        host.run_slice(fixture).expect("synthetic fixture loads");
        assert_eq!(host.token_live(), 1, "cycle {cycle}");
        assert!(host.engine_token_live());
        assert_eq!(host.store_statistics().0, 1, "cycle {cycle}");
        assert!(matches!(
            host.run_slice(fixture),
            Err(HostError::WorldAlreadyLoaded)
        ));
        assert_triangle(host);
        host.unload_slice().unwrap();
        assert_eq!(host.token_live(), 0, "cycle {cycle}");
        assert!(!host.engine_token_live());
        let (live, slots) = host.store_statistics();
        assert_eq!(live, 0, "cycle {cycle}");
        if let Some(expected) = first_slots {
            assert_eq!(slots, expected, "cycle {cycle}");
        } else {
            first_slots = Some(slots);
        }
    }
    println!(
        "PASS: 100 real C# load/step/export/unload cycles; native worlds and managed tokens drained"
    );
}

fn assert_failed_boots_release_the_claim(config: &ManagedHostConfig) {
    let mut invalid = config.clone();
    invalid.bridge_type = "PortableFixture.MissingBridge, PortableFixture".into();
    assert!(matches!(
        DisunityHost::boot(&invalid),
        Err(HostError::Hostfxr(_))
    ));
}

#[test]
fn explicit_bridge_exports_transforms_and_drains_for_one_hundred_cycles() {
    let root = workspace();
    let config = build_fixture(&root);
    assert_failed_boots_release_the_claim(&config);
    let mut host = DisunityHost::boot(&config).expect("explicit host boots after failed boots");
    assert!(matches!(
        DisunityHost::boot(&config),
        Err(HostError::AlreadyBooted)
    ));
    assert!(matches!(host.export_objects(), Err(HostError::NoWorld)));
    let fixture = root.join("csharp/PortableFixture/triangle.fixture");
    assert!(host.run_slice(&root.join("missing.fixture")).is_err());
    assert_eq!(host.token_live(), 0);
    assert!(!host.engine_token_live());
    assert_eq!(host.store_statistics().0, 0);
    assert_failed_runs_drain(&mut host, &root);
    assert_lifecycle_soak(&mut host, &fixture);
    assert_managed_lighting(&mut host, &root);
    presentation_base::assert_export_from_base(&mut host, &root);
    assert_pipeline_renders_after_each_advance(&mut host, &root);
    assert_presentation_cameras(&mut host, &root);
    assert_player_textures(&mut host, &root);
    assert_player_meshes(&mut host, &root);
    assert_player_distance_field_atlas(&mut host, &root);
    assert_managed_overlay_order_and_clipping(&mut host, &root);
    assert_managed_triangle_round_trip(&mut host, &root);
    assert_a_canvas_renderer_over_a_render_texture_reaches_the_ui_draw_as_a_target(
        &mut host, &root,
    );
    presentation_base::assert_ui_samples_the_drawn_render_target(&mut host, &root);
    assert_gpu_flush(&mut host, &root);
    assert_graphics_snapshot(&mut host, &root);
    host.run_slice(&fixture).unwrap();
    assert_cross_language_writes(&mut host);
    drop(host);
    let host = DisunityHost::boot(&config).unwrap();
    assert_eq!(host.store_statistics().0, 0, "drop unloads an active world");
    assert_eq!(host.token_live(), 0, "drop frees the managed token");
}

fn assert_failed_runs_drain(host: &mut DisunityHost, root: &Path) {
    for _ in 0..2 {
        assert!(
            host.run_slice(&root.join("csharp/PortableFixture/load-failure.fixture"))
                .is_err()
        );
        assert_eq!(host.store_statistics().0, 0);
        assert_eq!(host.token_live(), 0);
        assert!(!host.engine_token_live());
    }
    assert_callback_failure(host, root, "callback-failure.fixture");
    assert_callback_failure(host, root, "long-failure.fixture");
}

fn assert_callback_failure(host: &mut DisunityHost, root: &Path, fixture: &str) {
    host.run_slice(&root.join("csharp/PortableFixture").join(fixture))
        .unwrap();
    let failed = host.advance(1, 100).unwrap_err();
    assert!(
        matches!(&failed, HostError::Managed(message) if message.contains("managed callback failure λ")),
        "{failed:?}"
    );
    assert!(
        host.export_objects().unwrap().is_empty(),
        "failure teardown retires ABI object bindings"
    );
    let faulted = host.advance(0, 1).unwrap_err();
    assert!(matches!(
        faulted,
        HostError::Native {
            reason: worldrunner_disunity_runtime::DisunityErrorReason::Faulted,
            ..
        }
    ));
    host.unload_slice().unwrap();
    assert_eq!(host.store_statistics().0, 0);
    assert_eq!(host.token_live(), 0);
}

fn assert_cross_language_writes(host: &mut DisunityHost) {
    let object = host.export_objects().unwrap()[0].object;
    host.set_position(object, [17.0, 23.0, 31.0]).unwrap();
    assert_eq!(host.managed_position(object).unwrap(), [17.0, 23.0, 31.0]);
    host.advance(1, 100).unwrap();
    assert_eq!(host.managed_position(object).unwrap(), [17.0, 23.0, 31.0]);
    let native = host
        .export_objects()
        .unwrap()
        .into_iter()
        .find(|row| row.object == object)
        .unwrap();
    assert_eq!([native.x, native.y, native.z], [17.0, 23.0, 31.0]);
}

/// The x of the object the fixture's pipeline moves each time its Render runs.
fn pipeline_probe_x(host: &DisunityHost) -> f32 {
    let states = host.export_objects().unwrap();
    let probes: Vec<_> = states
        .iter()
        .filter(|state| (state.y - 7.0).abs() < f32::EPSILON)
        .collect();
    assert_eq!(probes.len(), 1, "one probe object: {states:?}");
    probes[0].x
}

fn assert_pipeline_renders_after_each_advance(host: &mut DisunityHost, root: &Path) {
    host.run_slice(&root.join("csharp/PortableFixture/pipeline.fixture"))
        .unwrap();
    // The fixture's own first step rendered once, which put the probe at 100 + 10 * renders.
    assert!((pipeline_probe_x(host) - 110.0).abs() < f32::EPSILON);
    for renders in [2.0_f32, 3.0, 4.0] {
        host.advance(1, 100).unwrap();
        let expected = 10.0_f32.mul_add(renders, 100.0);
        assert!(
            (pipeline_probe_x(host) - expected).abs() < f32::EPSILON,
            "each advance renders the frame once"
        );
    }
    host.unload_slice().unwrap();
}

fn assert_managed_lighting(host: &mut DisunityHost, root: &Path) {
    use worldrunner_world_simulation::presentation::SpriteLighting;
    host.run_slice(&root.join("csharp/PortableFixture/lit-sprites.fixture"))
        .unwrap();
    for expected in [[0.05, 0.2, 0.450_000_02, 0.5], [0.1, 0.1, 0.6, 0.5]] {
        let sprites = host.export_sprites().unwrap();
        assert_eq!(sprites.len(), 3);
        for (sprite, _) in sprites {
            assert_eq!(sprite.lighting, SpriteLighting::Global);
            assert_eq!(sprite.color.map(f32::to_bits), expected.map(f32::to_bits));
        }
        let frame = host.export_presentation([80, 40], 8).unwrap();
        assert_eq!(frame.quads.len(), 3);
        for quad in frame.quads {
            assert_eq!(quad.lighting, SpriteLighting::Global);
            assert_eq!(quad.color.map(f32::to_bits), expected.map(f32::to_bits));
        }
        host.advance(1, 100).unwrap();
    }
    host.unload_slice().unwrap();
}

fn assert_presentation_cameras(host: &mut DisunityHost, root: &Path) {
    use worldrunner_camera::CameraLens;
    let fixtures = root.join("csharp/PortableFixture");
    host.run_slice(&fixtures.join("perspective.fixture"))
        .unwrap();
    let frame = host.export_presentation([80, 40], 8).unwrap();
    let lens = frame.camera_state.expect("a presented camera").lens;
    let CameraLens::Perspective {
        vertical_fov_radians,
        near_meters,
        far_meters,
    } = lens
    else {
        panic!("expected a perspective lens, got {lens:?}");
    };
    assert!((vertical_fov_radians - std::f64::consts::FRAC_PI_2).abs() < 1e-6);
    assert_eq!((near_meters, far_meters), (0.5, 200.));
    assert!(frame.camera.is_some(), "the lens resolves to a view");
    host.unload_slice().unwrap();
    host.run_slice(&fixtures.join("camera-rect.fixture"))
        .unwrap();
    let failed = host.export_presentation([80, 40], 8).unwrap_err();
    assert!(
        matches!(&failed, HostError::Native { message, .. } if message.contains("rect")),
        "the player log must say why: {failed:?}"
    );
    host.unload_slice().unwrap();
}

#[path = "managed/array.rs"]
mod array;
#[path = "managed/presentation_base.rs"]
mod presentation_base;

fn assert_player_textures(host: &mut DisunityHost, root: &Path) {
    use worldrunner_disunity_runtime::{PlayerTexture, TextureDimension};
    const FIRST: u64 = 1 << 40;
    host.run_slice(&root.join("csharp/PortableFixture/texture.fixture"))
        .unwrap();
    let (identity, texture) = (FIRST..FIRST + 64)
        .find_map(|id| Some((id, host.player_texture(id, 0).unwrap()?)))
        .expect("the fixture's texture reaches the host");
    assert_eq!(
        texture,
        PlayerTexture {
            format: 4,
            width: 2,
            height: 1,
            mips: 1,
            linear: true,
            generation: 1,
            distance_spread: 0,
            depth: 0,
            dimension: TextureDimension::D2,
            graphics_format: 0,
            bytes: vec![9, 8, 7, 6, 5, 4, 3, 2],
        }
    );
    assert_player_sampler(host, identity);
    assert_eq!(host.player_texture(identity, 1).unwrap(), None);
    assert_eq!(host.player_texture(identity, 0).unwrap().unwrap(), texture);
    assert_eq!(host.player_texture(FIRST + 1000, 0).unwrap(), None);
    array::assert_player_array(host);
    host.unload_slice().unwrap();
}

fn assert_player_sampler(host: &DisunityHost, identity: u64) {
    use worldrunner_disunity_runtime::TextureSampler;
    let sampler = host.texture_sampler(identity).unwrap().expect("sampler");
    assert_eq!(
        sampler,
        TextureSampler {
            generation: 2,
            wrap_u: 1,
            wrap_v: 0,
            wrap_w: 0,
            filter: 2,
            aniso_level: 4,
            mip_bias: 0.0,
        }
    );
    assert_eq!(host.texture_sampler(identity + 1000).unwrap(), None);
}

fn assert_player_meshes(host: &mut DisunityHost, root: &Path) {
    const FIRST: u64 = 1 << 41;
    host.run_slice(&root.join("csharp/PortableFixture/mesh.fixture"))
        .unwrap();
    host.export_presentation([80, 40], 8).unwrap();
    let objects = host.mesh_objects().unwrap();
    assert_eq!(objects.len(), 1, "the fixture shows one mesh renderer");
    let object = &objects[0];
    assert!(object.mesh >= FIRST, "the mesh has a player mesh identity");
    assert_eq!(
        &object.local_to_world[12..15],
        &[3., -2., 0.],
        "the matrix places the object in the view basis"
    );
    assert_eq!(object.slots.len(), 2);
    assert_eq!(object.slots[0].color, [0.25, 0.5, 0.75, 1.]);
    assert_eq!(object.slots[1].color, [1.; 4], "an empty slot draws white");
    let texture = object.slots[0].texture;
    assert!(
        texture >= 1 << 40,
        "a main texture set after the material was assigned is the slot's texture"
    );
    assert_eq!(host.player_texture(texture, 0).unwrap().unwrap().width, 2);
    assert_player_mesh(host, object.mesh);
    assert_player_mesh_channels(host, object.mesh);
    assert_eq!(host.player_mesh(object.mesh, 1).unwrap(), None);
    assert_eq!(host.player_mesh(FIRST + 1000, 0).unwrap(), None);
    host.unload_slice().unwrap();
}

fn assert_player_mesh(host: &mut DisunityHost, identity: u64) {
    let mesh = host.player_mesh(identity, 0).unwrap().expect("the mesh");
    assert_eq!(mesh.generation, 1);
    assert_eq!(mesh.positions.len(), 4);
    assert_eq!(mesh.positions[2], [1., 1., 0.]);
    assert!(mesh.normals.is_empty(), "the fixture's mesh has no normals");
    assert_eq!(mesh.uvs[2], [1., 1.]);
    assert!(mesh.colors.is_empty());
    assert_eq!(mesh.indices, vec![0, 2, 1, 0, 3, 2]);
    let runs: Vec<_> = mesh
        .submeshes
        .iter()
        .map(|r| (r.slot, r.first_index, r.index_count))
        .collect();
    assert_eq!(runs, vec![(0, 0, 3), (1, 3, 3)]);
    assert_eq!(
        mesh.left_out, 1,
        "the line sub-mesh is left out of the fixed mesh"
    );
}

fn assert_player_mesh_channels(host: &DisunityHost, identity: u64) {
    use worldrunner_disunity_runtime::MeshRange;
    let mesh = host
        .mesh_channels_since(identity, 0)
        .unwrap()
        .expect("the channels");
    assert_eq!((mesh.generation, mesh.vertex_count), (1, 4));
    let shape: Vec<_> = mesh
        .channels
        .iter()
        .map(|c| (c.number, c.dimension, c.data.len()))
        .collect();
    assert_eq!(shape, vec![(0, 3, 12), (2, 4, 16), (4, 2, 8), (5, 2, 8)]);
    assert_eq!(&mesh.channels[0].data[6..9], &[1., 1., 0.]);
    assert_eq!(&mesh.channels[3].data[2..4], &[0.5, 0.]);
    assert_eq!(mesh.indices, vec![0, 2, 1, 0, 3, 2, 0, 1, 1, 2]);
    let range = |start, count, topology| MeshRange {
        start,
        count,
        base_vertex: 0,
        topology,
    };
    assert_eq!(
        mesh.ranges,
        vec![range(0, 3, 0), range(3, 3, 0), range(6, 4, 2)]
    );
    assert_eq!(host.mesh_channels_since(identity, 1).unwrap(), None);
    assert_eq!(host.mesh_channels_since(identity, 0).unwrap(), Some(mesh));
    assert_eq!(host.mesh_channels_since(identity + 1000, 0).unwrap(), None);
}

fn assert_player_distance_field_atlas(host: &mut DisunityHost, root: &Path) {
    const FIRST: u64 = 1 << 40;
    host.run_slice(&root.join("csharp/PortableFixture/atlas.fixture"))
        .unwrap();
    let atlas = (FIRST..FIRST + 64)
        .find_map(|id| host.player_texture(id, 0).unwrap())
        .expect("the fixture's atlas reaches the host");
    assert_eq!((atlas.format, atlas.width, atlas.height), (1, 64, 64));
    assert_eq!(
        atlas.distance_spread, 4,
        "the distance field glyph marks the atlas"
    );
    assert!(
        atlas.bytes.iter().any(|byte| *byte > 200),
        "the glyph was drawn"
    );
    host.unload_slice().unwrap();
}

/// What the fake executor saw in one flush: the dispatches it ran, as kernel, groups and the names
/// of the values bound.
type Seen = Vec<(u32, [u32; 3], Vec<String>)>;

/// What a flush read of the fixture's texture and mesh: the texture's width, its sampler's
/// anisotropy, and the mesh's vertex and index counts.
type SeenAssets = (u32, u32, u32, usize);

/// Reads the compute fixture's texture and mesh from inside a flush, where the host is borrowed.
fn flush_assets(
    flush: &GpuFlush<'_>,
) -> Result<SeenAssets, worldrunner_disunity_runtime::HostError> {
    const TEXTURES: u64 = 1 << 40;
    const MESHES: u64 = 1 << 41;
    let (identity, texture) = (TEXTURES..TEXTURES + 64)
        .find_map(|id| {
            flush
                .player_texture(id, 0)
                .transpose()
                .map(|read| read.map(|t| (id, t)))
        })
        .transpose()?
        .expect("the fixture's texture is readable in a flush");
    let sampler = flush.texture_sampler(identity)?.expect("its sampler");
    let mesh = (MESHES..MESHES + 64)
        .find_map(|id| flush.mesh_channels_since(id, 0).transpose())
        .transpose()?
        .expect("the fixture's mesh channels are readable in a flush");
    Ok((
        texture.width,
        sampler.aniso_level,
        mesh.vertex_count,
        mesh.indices.len(),
    ))
}

/// Answers a pixel read with a texel that names its column and row in the render texture:
/// (column, row, 0.5, 1).
fn answer_read(
    flush: &mut GpuFlush<'_>,
    request: u64,
    [x, y, width, height]: [u32; 4],
) -> Result<(), String> {
    let mut texels = Vec::new();
    for row in y..y + height {
        for column in x..x + width {
            texels.extend([column as f32, row as f32, 0.5, 1.0]);
        }
    }
    flush
        .write_texture_pixels(request, &texels)
        .map_err(|error| error.to_string())
}

/// A fake executor: for each dispatch it states a group size for a kernel that has none, and
/// writes `kernel * 100 + groups` into the first buffer bound at the kernel's own slot.
fn fake_executor(
    log: std::rc::Rc<std::cell::RefCell<Vec<Seen>>>,
    assets: std::rc::Rc<std::cell::RefCell<Vec<SeenAssets>>>,
    work_log: std::rc::Rc<std::cell::RefCell<Vec<Vec<OffscreenWork>>>>,
) -> impl FnMut(&mut GpuFlush<'_>) -> Result<(), String> + 'static {
    move |flush| {
        assets
            .borrow_mut()
            .push(flush_assets(flush).map_err(|error| error.to_string())?);
        let snapshot = flush.snapshot().map_err(|error| error.to_string())?;
        work_log.borrow_mut().push(snapshot.work.to_vec());
        let mut seen = Seen::new();
        for item in &snapshot.work {
            if let OffscreenWork::ReadPixels {
                request,
                x,
                y,
                width,
                height,
                ..
            } = item
            {
                answer_read(flush, *request, [*x, *y, *width, *height])?;
                continue;
            }
            let OffscreenWork::Dispatch {
                shader,
                kernel,
                groups,
                bindings,
            } = item
            else {
                continue;
            };
            let held = snapshot
                .compute_shaders
                .get(shader)
                .ok_or("a dispatch without its compute shader")?;
            if held.kernels[*kernel as usize].thread_group_size.is_none() {
                flush
                    .set_kernel_thread_group_size(shader.to_bits(), *kernel, [4, 2, 1])
                    .map_err(|error| error.to_string())?;
            }
            let ints = bindings
                .properties
                .ints
                .iter()
                .map(|(name, _)| name.clone());
            let buffers = bindings.buffers.iter().map(|(name, _)| name.clone());
            seen.push((*kernel, *groups, ints.chain(buffers).collect()));
            let Some((_, buffer)) = bindings.buffers.first() else {
                return Err("a dispatch without a buffer".into());
            };
            let [x, y, z] = *groups;
            let value = kernel * 100 + x * y * z;
            flush
                .write_compute_buffer(
                    buffer.to_bits(),
                    u64::from(*kernel) * 4,
                    &value.to_le_bytes(),
                )
                .map_err(|error| error.to_string())?;
        }
        log.borrow_mut().push(seen);
        Ok(())
    }
}

fn assert_graphics_snapshot(host: &mut DisunityHost, root: &Path) {
    host.run_slice(&root.join("csharp/PortableFixture/offscreen.fixture"))
        .unwrap();
    let snapshot = host.graphics_snapshot().unwrap();
    let [
        OffscreenWork::CameraRender {
            camera,
            target: camera_target,
        },
        OffscreenWork::Blit {
            source: TextureRef::Render(blit_source),
            target: TargetRef::Render(blit_target),
            material: Some(material),
            pass: -1,
        },
    ] = snapshot.work.as_slice()
    else {
        panic!(
            "the managed side recorded a camera render and a blit: {:?}",
            snapshot.work
        );
    };
    assert_eq!(
        blit_source, camera_target,
        "the blit reads what the camera drew"
    );
    assert_ne!(blit_target, camera_target);
    let view = &snapshot.cameras[camera];
    assert_eq!(view.settings.culling_mask, 1 << 3);
    assert_eq!(view.settings.target_texture, Some(*camera_target));
    assert_eq!(view.world_matrix[12..15], [1.0, 2.0, 3.0]);
    let size = |id| {
        let texture = &snapshot.render_textures[id];
        (texture.width, texture.height)
    };
    assert_eq!((size(camera_target), size(blit_target)), ((8, 8), (16, 4)));
    let blit_shader = snapshot.materials[material].shader;
    assert_eq!(snapshot.shaders[&blit_shader].name, "Fixture/Blit");
    // The mesh object is active only around the camera render, so it is inactive when the snapshot
    // is taken and only the render's own set holds its renderer.
    let drawn = snapshot
        .record_renderers(0)
        .expect("the camera render has the renderers that were drawable when the script called it");
    assert_eq!(
        drawn.len(),
        1,
        "one object was active during the call: {drawn:?}"
    );
    assert_eq!(snapshot.renderers[drawn[0] as usize].layer, 3);
    assert_eq!(
        snapshot.record_renderers(1),
        None,
        "a blit draws no renderer"
    );
    assert!(
        host.graphics_snapshot().unwrap().work.is_empty(),
        "the records were taken once"
    );
    host.unload_slice().unwrap();
}

fn assert_gpu_flush(host: &mut DisunityHost, root: &Path) {
    let fixture = root.join("csharp/PortableFixture/compute.fixture");
    let log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let assets = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let work_log = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    host.set_gpu_flush(Box::new(fake_executor(
        log.clone(),
        assets.clone(),
        work_log.clone(),
    )))
    .unwrap();
    host.run_slice(&fixture).unwrap();
    let positions: Vec<_> = host
        .export_objects()
        .unwrap()
        .iter()
        .map(|state| host.managed_position(state.object).unwrap())
        .collect();
    assert!(
        positions.contains(&[2., 1., 0.5]),
        "the managed ReadPixels saw the texels the executor wrote through write_texture_pixels, bottom row first: {positions:?}"
    );
    assert!(
        positions.contains(&[6., 105., 421.]),
        "the managed GetData saw what the executor wrote (kernel 0: 6, kernel 1: 105) and the size it stated (4 2 1): {positions:?}"
    );
    let flushes = log.borrow().clone();
    assert_eq!(
        flushes.len(),
        3,
        "one flush for the group size, one for the queued blit before the buffer read and one for the pixel read"
    );
    let work = work_log.borrow();
    assert!(
        matches!(work[1].as_slice(), [OffscreenWork::Blit { .. }]),
        "the middle flush must take the fixture's Graphics.Blit and no other work: {:?}",
        work[1]
    );
    assert!(
        matches!(
            work[2].as_slice(),
            [OffscreenWork::ReadPixels {
                x: 1,
                y: 1,
                width: 2,
                height: 1,
                ..
            }]
        ),
        "the final flush must take only the fixture's pixel read: {:?}",
        work[2]
    );
    let names = vec!["_Width".to_owned(), "_Output".to_owned()];
    assert_eq!(
        flushes[0],
        vec![(0, [3, 2, 1], names.clone()), (1, [5, 1, 1], names)],
        "the first flush ran both dispatches in call order, each with the values it had"
    );
    assert!(
        flushes[1].is_empty() && flushes[2].is_empty(),
        "work already taken is not taken again"
    );
    assert_eq!(
        *assets.borrow(),
        vec![(2, 4, 4, 10); 3],
        "each flush read the texture (2 wide, anisotropy 4) and the mesh (4 vertices, 10 indices)"
    );
    host.unload_slice().unwrap();
    assert_gpu_flush_failure(host, &fixture);
    host.set_gpu_flush(Box::new(|_| Ok(()))).unwrap();
    let unstated = host.run_slice(&fixture).unwrap_err();
    assert!(
        matches!(&unstated, HostError::SliceRun { message, .. } if message.contains("ComputeShader.GetKernelThreadGroupSizes")),
        "an executor that states no group size leaves the managed call to throw: {unstated:?}"
    );
}

fn assert_gpu_flush_failure(host: &mut DisunityHost, fixture: &Path) {
    host.set_gpu_flush(Box::new(|_| Err("the device is lost".into())))
        .unwrap();
    let failed = host.run_slice(fixture).unwrap_err();
    assert!(
        matches!(&failed, HostError::SliceRun { message, .. } if message.contains("ComputeShader.GetKernelThreadGroupSizes") && !message.contains("the GPU flush failed")),
        "a failing flush does not throw; the call goes on and fails only for the group size nobody stated: {failed:?}"
    );
    assert_eq!(host.store_statistics().0, 0);
}

fn assert_managed_overlay_order_and_clipping(host: &mut DisunityHost, root: &Path) {
    use worldrunner_world_simulation::ui::presentation::UiDrawKind;
    host.run_slice(&root.join("csharp/PortableFixture/retained-ui.fixture"))
        .unwrap();
    let scene = host.export_presentation([64, 64], 8).unwrap();
    assert!(
        scene.quads.iter().any(|quad| !quad.overlay),
        "world canvas stays in the scene"
    );
    let ui = host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 7, "world canvas is absent from the overlay");
    let kinds = ui
        .draws
        .iter()
        .map(|draw| (draw.sorting_order, draw.kind))
        .collect::<Vec<_>>();
    assert_eq!(
        kinds,
        [
            (-3, UiDrawKind::Graphic),
            (7, UiDrawKind::Graphic),
            (7, UiDrawKind::Text),
            (7, UiDrawKind::Graphic),
            (7, UiDrawKind::Graphic),
            (7, UiDrawKind::Graphic),
            (7, UiDrawKind::Graphic)
        ]
    );
    assert!(
        ui.draws[1..]
            .windows(2)
            .all(|pair| pair[0].hierarchy_order < pair[1].hierarchy_order)
    );
    assert_eq!(ui.draws[3].clip_rect, [24, 24, 8, 8]);
    assert_eq!(ui.draws[0].clip_rect, [0, 0, 64, 64]);
    assert_eq!(ui.coverage.len(), 1);
    let Some(UiTexture::Coverage(key)) = ui.draws[2].texture else {
        panic!("text draws name coverage");
    };
    assert!(ui.coverage.contains_key(&key));
    host.unload_slice().unwrap();
    assert!(matches!(host.ui_presentation(), Err(HostError::NoWorld)));
}

fn assert_a_canvas_renderer_over_a_render_texture_reaches_the_ui_draw_as_a_target(
    host: &mut DisunityHost,
    root: &Path,
) {
    host.run_slice(&root.join("csharp/PortableFixture/ui-target.fixture"))
        .unwrap();
    host.export_presentation([64, 64], 8).unwrap();
    let ui = host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 1, "the mesh exports one quad");
    let Some(UiTexture::Target(target)) = ui.draws[0].texture else {
        panic!(
            "a render texture is drawn as a target, not {:?}",
            ui.draws[0].texture
        );
    };
    let held = host
        .render_texture(target.to_bits())
        .expect("the id names a render texture the world holds");
    assert_eq!((held.width, held.height), (16, 8));
    assert!(
        host.render_texture(target.to_bits() + 1).is_err(),
        "the world holds no other render texture"
    );
    host.unload_slice().unwrap();
}

fn assert_managed_triangle_round_trip(host: &mut DisunityHost, root: &Path) {
    use worldrunner_world_simulation::ui::presentation::UiDrawKind;
    host.run_slice(&root.join("csharp/PortableFixture/ui-triangle.fixture"))
        .unwrap();
    host.export_presentation([64, 64], 8).unwrap();
    let ui = host.ui_presentation().unwrap();
    assert_eq!(ui.draws.len(), 1, "the mesh exports one triangle");
    let draw = &ui.draws[0];
    assert_eq!(draw.kind, UiDrawKind::Graphic);
    assert!(!draw.depth_test);
    assert_eq!(
        draw.triangle_uv,
        Some([[0.125, 0.75], [0.375, 0.5], [0.625, 0.25]]),
        "all per-vertex UVs cross the ABI in top-row-origin coordinates"
    );
    assert_eq!(
        draw.corners,
        [
            [24., 28., 0.],
            [40., 28., 0.],
            [32., 44., 0.],
            [32., 44., 0.]
        ]
    );
    assert_eq!(draw.color, [0.25, 0.5, 0.75, 1.]);
    assert_eq!(draw.uv_rect, [0.; 4]);
    assert_eq!((draw.sorting_layer, draw.sorting_order), (0, -3));
    assert_eq!(draw.hierarchy_order, 1);
    assert_eq!(draw.clip_rect, [24, 28, 16, 16]);
    let Some(UiTexture::Image(identity)) = draw.texture else {
        panic!("a mesh over a texture draws an image");
    };
    let texture = host.player_texture(identity, 0).unwrap().unwrap();
    assert_eq!(texture.bytes, [255; 4]);
    assert!(ui.coverage.is_empty());
    host.unload_slice().unwrap();
}
