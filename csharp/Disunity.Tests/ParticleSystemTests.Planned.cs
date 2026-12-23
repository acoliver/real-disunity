using System.Text.Json;
using Disunity.Hosting;
using UnityEngine;

/// <summary>Loading the particle components of a player plan: every planned value, both component orders, and the
/// curve and gradient modes.</summary>
internal static partial class ParticleSystemTests
{
    /// <summary>The planned curve fields and where each loads. A field's place in this list, from 1, is its number, which
    /// makes its scalars and rotation order differ from every other field's.</summary>
    private static readonly (string Name, Func<ParticleSystem, ParticleSystem.MinMaxCurve> Read)[] PlannedCurves =
    [
        ("start_delay", s => s.main.startDelay), ("start_lifetime", s => s.main.startLifetime), ("start_speed", s => s.main.startSpeed),
        ("start_size_x", s => s.main.startSize), ("start_size_y", s => s.main.startSizeY), ("start_size_z", s => s.main.startSizeZ),
        ("start_rotation_z", s => s.main.startRotation), ("gravity_modifier", s => s.main.gravityModifier),
        ("rate_over_time", s => s.emission.rateOverTime), ("rate_over_distance", s => s.emission.rateOverDistance),
        ("size_x", s => s.sizeOverLifetime.size), ("size_y", s => s.sizeOverLifetime.sizeY), ("size_z", s => s.sizeOverLifetime.sizeZ),
        ("rotation_x", s => s.rotationOverLifetime.x), ("rotation_y", s => s.rotationOverLifetime.y), ("rotation_z", s => s.rotationOverLifetime.z),
        ("frame_over_time", s => s.textureSheetAnimation.frameOverTime), ("start_frame", s => s.textureSheetAnimation.startFrame),
        ("velocity_x", s => s.velocityOverLifetime.x), ("velocity_y", s => s.velocityOverLifetime.y), ("velocity_z", s => s.velocityOverLifetime.z),
        ("orbital_x", s => s.velocityOverLifetime.orbitalX), ("orbital_y", s => s.velocityOverLifetime.orbitalY),
        ("orbital_z", s => s.velocityOverLifetime.orbitalZ), ("velocity_offset_x", s => s.velocityOverLifetime.orbitalOffsetX),
        ("velocity_offset_y", s => s.velocityOverLifetime.orbitalOffsetY), ("velocity_offset_z", s => s.velocityOverLifetime.orbitalOffsetZ),
        ("radial_velocity", s => s.velocityOverLifetime.radial), ("speed_modifier", s => s.velocityOverLifetime.speedModifier),
        ("inherit_velocity_multiplier", s => s.inheritVelocity.curve), ("force_x", s => s.forceOverLifetime.x),
        ("force_y", s => s.forceOverLifetime.y), ("force_z", s => s.forceOverLifetime.z),
        ("external_forces_multiplier", s => s.externalForces.multiplier), ("limit_x", s => s.limitVelocityOverLifetime.limitX),
        ("limit_y", s => s.limitVelocityOverLifetime.limitY), ("limit_z", s => s.limitVelocityOverLifetime.limitZ),
        ("limit_magnitude", s => s.limitVelocityOverLifetime.limit), ("limit_drag", s => s.limitVelocityOverLifetime.drag),
        ("noise_strength_x", s => s.noise.strength), ("noise_strength_y", s => s.noise.strengthY),
        ("noise_strength_z", s => s.noise.strengthZ), ("noise_scroll_speed", s => s.noise.scrollSpeed),
    ];

    /// <summary>The fields planned in a mode other than one constant.</summary>
    private static readonly Dictionary<string, ParticleSystemCurveMode> PlannedModes = new()
    {
        ["start_lifetime"] = ParticleSystemCurveMode.TwoConstants,
        ["start_speed"] = ParticleSystemCurveMode.Curve,
        ["velocity_x"] = ParticleSystemCurveMode.TwoCurves,
        ["size_z"] = ParticleSystemCurveMode.Curve,
    };

    private const int BurstCurve = 90;

    private static void PlannedValuesLoad()
    {
        PlannedValuesLoadInBothOrders();
        PlannedGradientModes();
        AnUnknownPlannedModeFails();
        AnUnknownInfinityModeFailsOnlyInACurveTheModeUses();
    }

    private static void PlannedValuesLoadInBothOrders()
    {
        var meshes = new[] { new Mesh { name = "first" }, new Mesh { name = "second" } };
        var material = new Material(Material.SpriteLit);
        var options = new SceneLoadOptions(typeof(ParticleSystemTests).Assembly, _ => [])
        {
            ResourceAsset = (index, _) => index switch { 0 => meshes[0], 1 => meshes[1], 2 => material, _ => throw new InvalidOperationException($"asset {index} is not planned") },
        };
        var plan = Plan(
            PlannedObject("system first", PlannedSystem(), PlannedRenderer()),
            PlannedObject("renderer first", PlannedRenderer(), PlannedSystem()),
            PlannedObject("space"));
        using var loaded = DisunityHost.LoadScene(plan, options);
        var space = loaded.Objects[2].transform;
        foreach (var owner in loaded.Objects.Take(2))
        {
            Expect.Equal(1, owner.GetComponents<ParticleSystem>().Length, $"{owner.name}: one system");
            Expect.Equal(1, owner.GetComponents<ParticleSystemRenderer>().Length, $"{owner.name}: one renderer");
            var system = owner.GetComponent<ParticleSystem>()!;
            LoadedCurves(system);
            LoadedMain(system, space);
            LoadedShapeAndEmission(system);
            LoadedSheetAndModules(system);
            LoadedNoise(system);
            LoadedGradients(system);
            LoadedRenderer(owner.GetComponent<ParticleSystemRenderer>()!, meshes, material);
        }
        var first = loaded.Objects[0].GetComponent<ParticleSystem>()!;
        LoadedCurveModes(first);
    }

    private static void AnUnknownPlannedModeFails()
    {
        var options = new SceneLoadOptions(typeof(ParticleSystemTests).Assembly, _ => []);
        var unknown = Plan(PlannedObject("unknown", SpacelessSystem(5)));
        var failure = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(unknown, options), "an unknown gradient mode fails the load");
        Expect.That(failure.Message.Contains("ParticleSystemGradientMode 5"), $"the failure names the mode, got {failure.Message}");
    }

    private static void AnUnknownInfinityModeFailsOnlyInACurveTheModeUses()
    {
        var options = new SceneLoadOptions(typeof(ParticleSystemTests).Assembly, _ => []);
        var system = SpacelessSystem((int)ParticleSystemGradientMode.Color);
        system["start_delay"] = PlannedCurve(1, ParticleSystemCurveMode.Constant, infinity: 4);
        using (var loaded = DisunityHost.LoadScene(Plan(PlannedObject("unused", system)), options))
        {
            var delay = loaded.Objects[0].GetComponent<ParticleSystem>()!.main.startDelay;
            Expect.Near(1.5f, delay.Evaluate(0.5f, 0.5f), "a constant loads beside unused curves with an unknown infinity mode");
        }
        foreach (var mode in new[] { ParticleSystemCurveMode.Curve, ParticleSystemCurveMode.TwoCurves })
        {
            system["start_delay"] = PlannedCurve(1, mode, infinity: 4);
            var used = Plan(PlannedObject("used", system));
            var failure = Expect.Catch<SceneLoadException>(() => DisunityHost.LoadScene(used, options), $"{mode}: an unknown infinity mode in a used curve fails the load");
            Expect.That(failure.Message.Contains("curve infinity mode 4"), $"the failure names the infinity mode, got {failure.Message}");
        }
    }

    private static string Plan(params object[] objects) => JsonSerializer.Serialize(new
    {
        scene = "particles", assets = Array.Empty<object>(), sprites = Array.Empty<object>(), textures = Array.Empty<object>(),
        fonts = Array.Empty<object>(), axes = Array.Empty<object>(), differences = Array.Empty<object>(), objects,
    });

    private static object PlannedObject(string name, params object[] components) => new
    {
        name, tag = "Untagged", layer = 0, active = true, parent = (int?)null, template = false,
        position = new[] { 0, 0, 0 }, rotation = new[] { 0, 0, 0, 1 }, scale = new[] { 1, 1, 1 }, rect = (object?)null, components,
    };

    private static object PlannedKey(float time, float value, (float In, float Out) slopes, int weightedMode, (float In, float Out) weights) =>
        new { time, value, in_slope = slopes.In, out_slope = slopes.Out, weighted_mode = weightedMode, in_weight = weights.In, out_weight = weights.Out };

    /// <summary>The upper curve is the line 1 + 2t and the lower one 4 + 4t.</summary>
    private static object PlannedCurve(int number, ParticleSystemCurveMode mode, bool empty = false, int infinity = 2) => new
    {
        mode = (int)mode,
        scalar_max = number + 0.5f,
        scalar_min = mode == ParticleSystemCurveMode.TwoCurves ? 0f : number + 0.25f,
        max_curve = new
        {
            keys = empty ? [] : new[] { PlannedKey(0f, 1f, (0.5f, 2f), 0, (0.1f, 0.2f)), PlannedKey(1f, 3f, (2f, 0.75f), 1, (0.3f, 0.4f)) },
            pre_infinity = infinity, post_infinity = infinity, rotation_order = number,
        },
        min_curve = new
        {
            keys = empty ? [] : new[] { PlannedKey(0f, 4f, (0.25f, 4f), 2, (0.15f, 0.25f)), PlannedKey(1f, 8f, (4f, 1.25f), 0, (0.35f, 0.45f)) },
            pre_infinity = infinity, post_infinity = infinity, rotation_order = number + 100,
        },
    };

    private static object PlannedGradient(int mode, float tint) => new
    {
        mode,
        max_color = new[] { tint, 0.11f, 0.12f, 0.13f },
        min_color = new[] { tint, 0.21f, 0.22f, 0.23f },
        max_gradient = new
        {
            colors = Entries([0.2f, 0.4f, 0.6f, 0.9f], [0.6f, 0.8f, 1f, 0.5f], [0f, 0f, 0f, 0.1f]),
            color_times = new[] { 13107, 52428, 0, 0, 0, 0, 0, 0 },
            alpha_times = new[] { 0, 32768, 65535, 0, 0, 0, 0, 0 },
            mode = 0, color_space = -1, color_key_count = 2, alpha_key_count = 3,
        },
        min_gradient = new
        {
            colors = Entries([0.15f, 0.25f, 0.35f, 0.45f], [0.55f, 0.65f, 0.75f, 0.85f]),
            color_times = new[] { 26214, 65535, 0, 0, 0, 0, 0, 0 },
            alpha_times = new[] { 45875, 65535, 0, 0, 0, 0, 0, 0 },
            mode = 1, color_space = 1, color_key_count = 2, alpha_key_count = 2,
        },
    };

    private static float[][] Entries(params float[][] used) =>
        Enumerable.Range(0, 8).Select(i => i < used.Length ? used[i] : [0f, 0f, 0f, 0f]).ToArray();

    private static Dictionary<string, object?> PlannedSystem(int startColorMode = 2)
    {
        var system = new Dictionary<string, object?>
        {
            ["type"] = "ParticleSystem", ["duration"] = 12f, ["simulation_speed"] = 1.75f, ["loop_flag"] = false, ["prewarm"] = true,
            ["play_on_awake"] = false, ["simulation_space"] = 2, ["custom_simulation_space"] = 2, ["scaling_mode"] = 2,
            ["initial_enabled"] = false, ["start_color"] = PlannedGradient(startColorMode, 0.31f), ["max_particles"] = 321,
            ["size_3d"] = true,
        };
        foreach (var (number, (name, _)) in PlannedCurves.Select((entry, i) => (i + 1, entry)))
            system[name] = PlannedCurve(number, PlannedModes.GetValueOrDefault(name), name == "size_z");
        PlanShapeAndEmission(system);
        PlanModules(system);
        return system;
    }

    private static void PlanShapeAndEmission(Dictionary<string, object?> system)
    {
        system["shape_enabled"] = false;
        system["shape_type"] = 5;
        system["shape_angle"] = 33f;
        system["shape_length"] = 6.5f;
        system["shape_box_thickness"] = new[] { 0.41f, 0.42f, 0.43f };
        system["shape_radius_thickness"] = 0.62f;
        system["shape_donut_radius"] = 0.72f;
        system["shape_position"] = new[] { 1.1f, 1.2f, 1.3f };
        system["shape_rotation"] = new[] { 2.1f, 2.2f, 2.3f };
        system["shape_scale"] = new[] { 3.1f, 3.2f, 3.3f };
        system["shape_radius"] = 4.4f;
        system["shape_arc"] = 270f;
        system["emission_enabled"] = false;
        system["bursts"] = new[]
        {
            new { time = 0.5f, count = PlannedCurve(BurstCurve, ParticleSystemCurveMode.Constant), cycles = 4, interval = 0.125f, probability = 0.8f },
            new { time = 1.5f, count = PlannedCurve(BurstCurve + 1, ParticleSystemCurveMode.Constant), cycles = 6, interval = 0.375f, probability = 0.6f },
        };
    }

    private static void PlanModules(Dictionary<string, object?> system)
    {
        foreach (var flag in new[]
        {
            "size_over_lifetime_enabled", "size_separate_axes", "rotation_over_lifetime_enabled", "rotation_separate_axes",
            "color_over_lifetime_enabled", "texture_sheet_enabled", "velocity_enabled", "inherit_velocity_enabled", "force_enabled",
            "external_forces_enabled", "limit_velocity_enabled", "noise_enabled", "noise_separate_axes",
        }) system[flag] = true;
        system["color_over_lifetime"] = PlannedGradient(3, 0.51f);
        system["texture_sheet_mode"] = 1;
        system["texture_sheet_time_mode"] = 2;
        system["texture_sheet_fps"] = 24f;
        system["texture_tiles_x"] = 6;
        system["texture_tiles_y"] = 7;
        system["texture_animation_type"] = 1;
        system["texture_row_index"] = 3;
        system["texture_cycles"] = 5f;
        system["inherit_velocity_mode"] = 1;
        system["limit_dampen"] = 0.35f;
        system["noise_frequency"] = 0.9f;
        system["noise_damping"] = 0.45f;
        system["noise_octaves"] = 3;
        system["noise_octave_multiplier"] = 0.65f;
        system["noise_octave_scale"] = 2.5f;
        system["noise_quality"] = 1;
    }

    private static object PlannedRenderer() => new
    {
        type = "ParticleSystemRenderer", enabled = false, receive_shadows = false, dynamic_occludee = false, static_shadow_caster = true,
        shadow_casting_mode = 3, motion_vector_mode = 2, light_probe_usage = 2, reflection_probe_usage = 3, rendering_layer_mask = 40u,
        renderer_priority = -4, sorting_layer_id = 11, sorting_order = 7, materials = new int?[] { 2, null }, render_mode = 4,
        min_particle_size = 0.125f, max_particle_size = 0.875f, camera_velocity_scale = 1.5f, velocity_scale = 2.5f,
        length_scale = 3.5f, sorting_fudge = 4.5f, alignment = 2, pivot = new[] { 0.1f, 0.2f, 0.3f }, meshes = new int?[] { 0, null, 1 },
        vertex_streams = new[] { 3, 1, 4 }, mesh_weights = new[] { 0.75f, 0.25f, 2f, 8f },
    };

    private static void LoadedRenderer(ParticleSystemRenderer renderer, Mesh[] meshes, Material material)
    {
        Expect.That(!renderer.enabled && !renderer.receiveShadows && !renderer.allowOcclusionWhenDynamic && renderer.staticShadowCaster, "renderer switches");
        Expect.Sequence([3, 2, 2, 3, -4, 11, 7],
            [(int)renderer.shadowCastingMode, (int)renderer.motionVectorGenerationMode, (int)renderer.lightProbeUsage,
                (int)renderer.reflectionProbeUsage, renderer.rendererPriority, renderer.sortingLayerID, renderer.sortingOrder], "common renderer numbers");
        Expect.Equal(40u, renderer.renderingLayerMask, "renderingLayerMask");
        Expect.Sequence(new[] { material, null }, renderer.sharedMaterials, "material slots");
        Expect.Equal(ParticleSystemRenderMode.Mesh, renderer.renderMode, "renderMode");
        Expect.Equal(ParticleSystemRenderSpace.Local, renderer.alignment, "alignment");
        Expect.Sequence([0.125f, 0.875f, 1.5f, 2.5f, 3.5f, 4.5f],
            [renderer.minParticleSize, renderer.maxParticleSize, renderer.cameraVelocityScale, renderer.velocityScale,
                renderer.lengthScale, renderer.sortingFudge], "particle renderer numbers");
        Expect.Equal(new Vector3(0.1f, 0.2f, 0.3f), renderer.pivot, "pivot");
        Expect.That(renderer.mesh == meshes[0], "the first planned mesh is the mesh");
        Expect.Sequence(new[] { meshes[0], null, meshes[1] }, renderer.meshes, "the mesh list with its empty slot");
        Expect.Sequence([0.75f, 0.25f, 2f, 8f], renderer.meshWeights, "mesh weights");
        Expect.Sequence(new byte[] { 3, 1, 4 }, renderer.vertexStreams, "vertex streams");
    }

    private static void LoadedConstant(ParticleSystem.MinMaxCurve curve, int number, string what)
    {
        Expect.Equal(ParticleSystemCurveMode.Constant, curve.mode, $"{what} mode");
        Expect.Near(number + 0.5f, curve.constant, $"{what} constant");
        Expect.Near(number + 0.5f, curve.constantMax, $"{what} constantMax");
        Expect.Near(number + 0.25f, curve.constantMin, $"{what} constantMin");
    }

    private static void LoadedCurves(ParticleSystem system)
    {
        foreach (var (number, (name, read)) in PlannedCurves.Select((entry, i) => (i + 1, entry)))
        {
            var curve = read(system);
            var mode = PlannedModes.GetValueOrDefault(name);
            Expect.Equal(mode, curve.mode, $"{name} mode");
            if (mode == ParticleSystemCurveMode.Constant) LoadedConstant(curve, number, name);
            Expect.Near(number + 0.5f, curve.curveMultiplier, $"{name} multiplier");
            curve.mode = ParticleSystemCurveMode.TwoCurves;
            Expect.Equal(number, curve.curveMax!.rotationOrder, $"{name} upper curve");
            Expect.Equal(number + 100, curve.curveMin!.rotationOrder, $"{name} lower curve");
        }
    }

    private static void LoadedCurveModes(ParticleSystem system)
    {
        var constants = system.main.startLifetime;
        var single = system.main.startSpeed;
        var pair = system.velocityOverLifetime.x;
        var constant = system.main.startDelay;
        foreach (var time in new[] { 0.25f, 0.75f })
        {
            Expect.Near(1.5f, constant.Evaluate(time, 0.5f), "a constant");
            Expect.Near(2.25f, constants.Evaluate(time, 0f), "two constants, lower");
            Expect.Near(2.5f, constants.Evaluate(time, 1f), "two constants, upper");
            Expect.Near((1f + 2f * time) * 3.5f, single.Evaluate(time, 0.5f), "a curve");
            Expect.Near((4f + 4f * time) * 19.5f, pair.Evaluate(time, 0f), "two curves, lower", 1e-3f);
            Expect.Near((1f + 2f * time) * 19.5f, pair.Evaluate(time, 1f), "two curves, upper", 1e-3f);
        }
        var empty = system.sizeOverLifetime.sizeZ;
        Expect.Equal(0, empty.curve!.length, "a curve without keys");
        LoadedKeys(single.curve!);
    }

    private static void LoadedKeys(AnimationCurve curve)
    {
        Expect.Equal(WrapMode.ClampForever, curve.preWrapMode, "pre infinity");
        Expect.Equal(WrapMode.ClampForever, curve.postWrapMode, "post infinity");
        var keys = curve.keys;
        Expect.Equal(2, keys.Length, "key count");
        Expect.Sequence([0f, 1f, 0.5f, 2f, 0.1f, 0.2f], [keys[0].time, keys[0].value, keys[0].inTangent, keys[0].outTangent, keys[0].inWeight, keys[0].outWeight], "first key");
        Expect.Sequence([1f, 3f, 2f, 0.75f, 0.3f, 0.4f], [keys[1].time, keys[1].value, keys[1].inTangent, keys[1].outTangent, keys[1].inWeight, keys[1].outWeight], "second key");
        Expect.Equal(WeightedMode.None, keys[0].weightedMode, "an unweighted key with weights");
        Expect.Equal(WeightedMode.In, keys[1].weightedMode, "a weighted key");
    }

    private static void LoadedMain(ParticleSystem system, Transform space)
    {
        var main = system.main;
        Expect.Near(12f, main.duration, "duration");
        Expect.Near(1.75f, main.simulationSpeed, "simulationSpeed");
        Expect.That(!main.loop && main.prewarm && !main.playOnAwake, "loop, prewarm and playOnAwake");
        Expect.That(system.isStopped, "playOnAwake false leaves the loaded system stopped");
        Expect.Equal(ParticleSystemSimulationSpace.Custom, main.simulationSpace, "simulationSpace");
        Expect.That(main.customSimulationSpace == space, "the custom space is the planned object's transform");
        Expect.Equal((ParticleSystemScalingMode)2, main.scalingMode, "scalingMode");
        Expect.Equal(321, main.maxParticles, "maxParticles");
        Expect.That(!main.enabled && main.startSize3D, "initial enabled and 3D size");
    }

    private static void LoadedShapeAndEmission(ParticleSystem system)
    {
        var shape = system.shape;
        Expect.That(!shape.enabled, "shape enabled");
        Expect.Equal(ParticleSystemShapeType.Box, shape.shapeType, "shapeType");
        Expect.Sequence([33f, 6.5f, 0.62f, 0.72f, 4.4f, 270f],
            [shape.angle, shape.length, shape.radiusThickness, shape.donutRadius, shape.radius, shape.arc], "shape numbers");
        Expect.Equal(new Vector3(0.41f, 0.42f, 0.43f), shape.boxThickness, "boxThickness");
        Expect.Equal(new Vector3(1.1f, 1.2f, 1.3f), shape.position, "shape position");
        Expect.Equal(new Vector3(2.1f, 2.2f, 2.3f), shape.rotation, "shape rotation");
        Expect.Equal(new Vector3(3.1f, 3.2f, 3.3f), shape.scale, "shape scale");
        Expect.That(!system.emission.enabled, "emission enabled");
        var bursts = system.emission.bursts;
        Expect.Equal(2, bursts.Length, "bursts");
        Expect.Sequence([0.5f, 4f, 0.125f, 0.8f], [bursts[0].time, bursts[0].cycleCount, bursts[0].repeatInterval, bursts[0].probability], "first burst");
        Expect.Sequence([1.5f, 6f, 0.375f, 0.6f], [bursts[1].time, bursts[1].cycleCount, bursts[1].repeatInterval, bursts[1].probability], "second burst");
        LoadedConstant(bursts[0].count, BurstCurve, "first burst count");
        LoadedConstant(bursts[1].count, BurstCurve + 1, "second burst count");
    }

    private static void LoadedSheetAndModules(ParticleSystem system)
    {
        Expect.That(system.sizeOverLifetime.enabled && system.sizeOverLifetime.separateAxes, "size over lifetime flags");
        Expect.That(system.rotationOverLifetime.enabled && system.rotationOverLifetime.separateAxes, "rotation over lifetime flags");
        Expect.That(system.colorOverLifetime.enabled && system.velocityOverLifetime.enabled, "color and velocity flags");
        Expect.That(system.inheritVelocity.enabled && system.forceOverLifetime.enabled, "inherit velocity and force flags");
        Expect.That(system.externalForces.enabled && system.limitVelocityOverLifetime.enabled, "external force and limit flags");
        Expect.Equal(1, system.inheritVelocity.mode, "inherit velocity mode");
        Expect.Near(0.35f, system.limitVelocityOverLifetime.dampen, "dampen");
        var sheet = system.textureSheetAnimation;
        Expect.That(sheet.enabled, "sheet enabled");
        Expect.Equal(ParticleSystemAnimationMode.Sprites, sheet.mode, "sheet mode");
        Expect.Equal(ParticleSystemAnimationTimeMode.FPS, sheet.timeMode, "sheet time mode");
        Expect.Equal(ParticleSystemAnimationType.SingleRow, sheet.animation, "sheet animation");
        Expect.Sequence([24f, 6f, 7f, 3f, 5f], [sheet.fps, sheet.numTilesX, sheet.numTilesY, sheet.rowIndex, sheet.cycleCount], "sheet numbers");
    }

    private static void LoadedNoise(ParticleSystem system)
    {
        var noise = system.noise;
        Expect.That(noise.enabled && noise.separateAxes, "noise flags");
        Expect.Sequence([0.9f, 0.45f, 3f, 0.65f, 2.5f, 1f],
            [noise.frequency, noise.damping, noise.octaveCount, noise.octaveMultiplier, noise.octaveScale, noise.quality], "noise numbers");
    }

    private static void ExpectColor(Color expected, Color actual, string what)
    {
        Expect.Near(expected.r, actual.r, $"{what} red", 1e-3f);
        Expect.Near(expected.g, actual.g, $"{what} green", 1e-3f);
        Expect.Near(expected.b, actual.b, $"{what} blue", 1e-3f);
        Expect.Near(expected.a, actual.a, $"{what} alpha", 1e-3f);
    }

    private static void UpperGradient(Func<float, Color> at, string what)
    {
        ExpectColor(new Color(0.3f, 0.5f, 0.7f, 0.62f), at(0.35f), $"{what} at 0.35");
        ExpectColor(new Color(0.5f, 0.7f, 0.9f, 0.38f), at(0.65f), $"{what} at 0.65");
    }

    private static void LowerGradient(Func<float, Color> at, string what)
    {
        ExpectColor(new Color(0.15f, 0.25f, 0.35f, 0.45f), at(0.35f), $"{what} at 0.35");
        ExpectColor(new Color(0.55f, 0.65f, 0.75f, 0.45f), at(0.65f), $"{what} at 0.65");
    }

    private static void LoadedGradients(ParticleSystem system)
    {
        var start = system.main.startColor;
        Expect.Equal(ParticleSystemGradientMode.TwoColors, start.mode, "start color mode");
        ExpectColor(new Color(0.31f, 0.11f, 0.12f, 0.13f), start.color, "start color");
        ExpectColor(new Color(0.31f, 0.11f, 0.12f, 0.13f), start.colorMax, "start upper color");
        ExpectColor(new Color(0.31f, 0.21f, 0.22f, 0.23f), start.colorMin, "start lower color");
        foreach (var factor in new[] { 0.25f, 0.75f })
            ExpectColor(new Color(0.31f, 0.21f - 0.1f * factor, 0.22f - 0.1f * factor, 0.23f - 0.1f * factor), start.Evaluate(0f, factor), "two colors");
        start.mode = ParticleSystemGradientMode.TwoGradients;
        UpperGradient(start.gradientMax!.Evaluate, "start upper gradient");
        LowerGradient(start.gradientMin!.Evaluate, "start lower gradient");

        var life = system.colorOverLifetime.color;
        Expect.Equal(ParticleSystemGradientMode.TwoGradients, life.mode, "color over lifetime mode");
        ExpectColor(new Color(0.51f, 0.11f, 0.12f, 0.13f), life.colorMax, "lifetime upper color");
        ExpectColor(new Color(0.51f, 0.21f, 0.22f, 0.23f), life.colorMin, "lifetime lower color");
        UpperGradient(time => life.Evaluate(time, 1f), "two gradients, upper");
        LowerGradient(time => life.Evaluate(time, 0f), "two gradients, lower");
        var (upper, lower) = (life.gradientMax!, life.gradientMin!);
        Expect.Equal((2, 3), (upper.colorKeyCount, upper.alphaKeyCount), "upper key counts");
        Expect.Equal((2, 2), (lower.colorKeyCount, lower.alphaKeyCount), "lower key counts");
        Expect.Equal((GradientMode.Blend, ColorSpace.Uninitialized), (upper.mode, upper.colorSpace), "upper blend");
        Expect.Equal((GradientMode.Fixed, ColorSpace.Linear), (lower.mode, lower.colorSpace), "lower blend");
    }

    private static void PlannedGradientModes()
    {
        var options = new SceneLoadOptions(typeof(ParticleSystemTests).Assembly, _ => []);
        var modes = new[] { ParticleSystemGradientMode.Color, ParticleSystemGradientMode.Gradient, ParticleSystemGradientMode.RandomColor };
        using var loaded = DisunityHost.LoadScene(Plan(modes.Select(mode => PlannedObject($"{mode}", SpacelessSystem((int)mode))).ToArray()), options);
        var colors = loaded.Objects.Select(owner => owner.GetComponent<ParticleSystem>()!.main.startColor).ToArray();
        Expect.Sequence(modes, colors.Select(color => color.mode), "the planned gradient modes");
        foreach (var time in new[] { 0.35f, 0.65f })
            ExpectColor(new Color(0.31f, 0.11f, 0.12f, 0.13f), colors[0].Evaluate(time, 0.5f), "one color");
        UpperGradient(time => colors[1].Evaluate(time, 0f), "a gradient");
        UpperGradient(factor => colors[2].Evaluate(0.9f, factor), "a random color");
    }

    private static Dictionary<string, object?> SpacelessSystem(int startColorMode)
    {
        var system = PlannedSystem(startColorMode);
        system["custom_simulation_space"] = null;
        return system;
    }
}
