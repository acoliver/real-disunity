using System.Text.Json;
using UnityEngine;

namespace Disunity.Hosting;

/// <summary>The particle components of a player plan. Module values are direct members of the component's object.</summary>
internal sealed partial class SceneLoader
{
    private ParticleSystem Particles(GameObject owner, JsonElement value)
    {
        var system = owner.AddComponent<ParticleSystem>();
        ParticleMain(system, value);
        ParticleStart(system, value);
        ParticleShape(system, value);
        ParticleEmission(system, value);
        ParticleSizeAndColor(system, value);
        ParticleSheet(system, value);
        ParticleVelocity(system, value);
        ParticleForces(system, value);
        ParticleLimitVelocity(system, value);
        ParticleNoise(system, value);
        return system;
    }

    /// <summary>A system attaches its renderer itself, so a planned renderer listed after it loads into that one.</summary>
    private ParticleSystemRenderer ParticleRenderer(GameObject owner, JsonElement value)
    {
        var renderer = owner.GetComponent<ParticleSystemRenderer>() ?? owner.AddComponent<ParticleSystemRenderer>();
        ApplyRenderer(renderer, value);
        renderer.renderMode = (ParticleSystemRenderMode)value.Int("render_mode");
        renderer.minParticleSize = value.Float("min_particle_size");
        renderer.maxParticleSize = value.Float("max_particle_size");
        renderer.cameraVelocityScale = value.Float("camera_velocity_scale");
        renderer.velocityScale = value.Float("velocity_scale");
        renderer.lengthScale = value.Float("length_scale");
        renderer.sortingFudge = value.Float("sorting_fudge");
        renderer.alignment = (ParticleSystemRenderSpace)value.Int("alignment");
        renderer.pivot = ParticleVector(value, "pivot");
        var meshes = value.GetProperty("meshes").EnumerateArray().Select(PlannedMesh).ToArray();
        renderer.meshes = meshes;
        renderer.mesh = meshes.FirstOrDefault();
        renderer.meshWeights = value.Floats("mesh_weights");
        renderer.vertexStreams = value.GetProperty("vertex_streams").EnumerateArray().Select(code => code.GetByte()).ToArray();
        return renderer;
    }

    private void ParticleMain(ParticleSystem system, JsonElement value)
    {
        var main = system.main;
        main.duration = value.Float("duration");
        main.simulationSpeed = value.Float("simulation_speed");
        main.loop = value.Bool("loop_flag");
        main.prewarm = value.Bool("prewarm");
        main.playOnAwake = value.Bool("play_on_awake");
        main.startDelay = ParticleCurve(value, "start_delay");
        main.simulationSpace = (ParticleSystemSimulationSpace)value.Int("simulation_space");
        main.customSimulationSpace = Bone(value.GetProperty("custom_simulation_space"));
        main.scalingMode = (ParticleSystemScalingMode)value.Int("scaling_mode");
    }

    /// <summary>The start rotation stays in radians, the unit the plan holds.</summary>
    private static void ParticleStart(ParticleSystem system, JsonElement value)
    {
        var main = system.main;
        main.enabled = value.Bool("initial_enabled");
        main.startLifetime = ParticleCurve(value, "start_lifetime");
        main.startSpeed = ParticleCurve(value, "start_speed");
        main.startColor = ParticleGradient(value, "start_color");
        main.startSize = ParticleCurve(value, "start_size_x");
        main.startSizeY = ParticleCurve(value, "start_size_y");
        main.startSizeZ = ParticleCurve(value, "start_size_z");
        main.startSize3D = value.Bool("size_3d");
        main.startRotation = ParticleCurve(value, "start_rotation_z");
        main.maxParticles = value.Int("max_particles");
        main.gravityModifier = ParticleCurve(value, "gravity_modifier");
    }

    private static void ParticleShape(ParticleSystem system, JsonElement value)
    {
        var shape = system.shape;
        shape.enabled = value.Bool("shape_enabled");
        shape.shapeType = (ParticleSystemShapeType)value.Int("shape_type");
        shape.angle = value.Float("shape_angle");
        shape.length = value.Float("shape_length");
        shape.boxThickness = ParticleVector(value, "shape_box_thickness");
        shape.radiusThickness = value.Float("shape_radius_thickness");
        shape.donutRadius = value.Float("shape_donut_radius");
        shape.position = ParticleVector(value, "shape_position");
        shape.rotation = ParticleVector(value, "shape_rotation");
        shape.scale = ParticleVector(value, "shape_scale");
        shape.radius = value.Float("shape_radius");
        shape.arc = value.Float("shape_arc");
    }

    private static void ParticleEmission(ParticleSystem system, JsonElement value)
    {
        var emission = system.emission;
        emission.enabled = value.Bool("emission_enabled");
        emission.rateOverTime = ParticleCurve(value, "rate_over_time");
        emission.rateOverDistance = ParticleCurve(value, "rate_over_distance");
        emission.bursts = value.GetProperty("bursts").EnumerateArray()
            .Select(burst => new ParticleSystem.Burst(burst.Float("time"), ParticleCurve(burst, "count"), burst.Int("cycles"),
                burst.Float("interval"), burst.Float("probability")))
            .ToArray();
    }

    private static void ParticleSizeAndColor(ParticleSystem system, JsonElement value)
    {
        var size = system.sizeOverLifetime;
        size.enabled = value.Bool("size_over_lifetime_enabled");
        size.size = ParticleCurve(value, "size_x");
        size.sizeY = ParticleCurve(value, "size_y");
        size.sizeZ = ParticleCurve(value, "size_z");
        size.separateAxes = value.Bool("size_separate_axes");
        var rotation = system.rotationOverLifetime;
        rotation.enabled = value.Bool("rotation_over_lifetime_enabled");
        rotation.x = ParticleCurve(value, "rotation_x");
        rotation.y = ParticleCurve(value, "rotation_y");
        rotation.z = ParticleCurve(value, "rotation_z");
        rotation.separateAxes = value.Bool("rotation_separate_axes");
        var color = system.colorOverLifetime;
        color.enabled = value.Bool("color_over_lifetime_enabled");
        color.color = ParticleGradient(value, "color_over_lifetime");
    }

    private static void ParticleSheet(ParticleSystem system, JsonElement value)
    {
        var sheet = system.textureSheetAnimation;
        sheet.enabled = value.Bool("texture_sheet_enabled");
        sheet.mode = (ParticleSystemAnimationMode)value.Int("texture_sheet_mode");
        sheet.timeMode = (ParticleSystemAnimationTimeMode)value.Int("texture_sheet_time_mode");
        sheet.fps = value.Float("texture_sheet_fps");
        sheet.frameOverTime = ParticleCurve(value, "frame_over_time");
        sheet.startFrame = ParticleCurve(value, "start_frame");
        sheet.numTilesX = value.Int("texture_tiles_x");
        sheet.numTilesY = value.Int("texture_tiles_y");
        sheet.animation = (ParticleSystemAnimationType)value.Int("texture_animation_type");
        sheet.rowIndex = value.Int("texture_row_index");
        sheet.cycleCount = (int)value.Float("texture_cycles");
    }

    private static void ParticleVelocity(ParticleSystem system, JsonElement value)
    {
        var velocity = system.velocityOverLifetime;
        velocity.enabled = value.Bool("velocity_enabled");
        velocity.x = ParticleCurve(value, "velocity_x");
        velocity.y = ParticleCurve(value, "velocity_y");
        velocity.z = ParticleCurve(value, "velocity_z");
        velocity.orbitalX = ParticleCurve(value, "orbital_x");
        velocity.orbitalY = ParticleCurve(value, "orbital_y");
        velocity.orbitalZ = ParticleCurve(value, "orbital_z");
        velocity.orbitalOffsetX = ParticleCurve(value, "velocity_offset_x");
        velocity.orbitalOffsetY = ParticleCurve(value, "velocity_offset_y");
        velocity.orbitalOffsetZ = ParticleCurve(value, "velocity_offset_z");
        velocity.radial = ParticleCurve(value, "radial_velocity");
        velocity.speedModifier = ParticleCurve(value, "speed_modifier");
    }

    private static void ParticleForces(ParticleSystem system, JsonElement value)
    {
        var inherit = system.inheritVelocity;
        inherit.enabled = value.Bool("inherit_velocity_enabled");
        inherit.mode = value.Int("inherit_velocity_mode");
        inherit.curve = ParticleCurve(value, "inherit_velocity_multiplier");
        var force = system.forceOverLifetime;
        force.enabled = value.Bool("force_enabled");
        force.x = ParticleCurve(value, "force_x");
        force.y = ParticleCurve(value, "force_y");
        force.z = ParticleCurve(value, "force_z");
        var external = system.externalForces;
        external.enabled = value.Bool("external_forces_enabled");
        external.multiplier = ParticleCurve(value, "external_forces_multiplier");
    }

    private static void ParticleLimitVelocity(ParticleSystem system, JsonElement value)
    {
        var limit = system.limitVelocityOverLifetime;
        limit.enabled = value.Bool("limit_velocity_enabled");
        limit.limitX = ParticleCurve(value, "limit_x");
        limit.limitY = ParticleCurve(value, "limit_y");
        limit.limitZ = ParticleCurve(value, "limit_z");
        limit.limit = ParticleCurve(value, "limit_magnitude");
        limit.dampen = value.Float("limit_dampen");
        limit.drag = ParticleCurve(value, "limit_drag");
    }

    private static void ParticleNoise(ParticleSystem system, JsonElement value)
    {
        var noise = system.noise;
        noise.enabled = value.Bool("noise_enabled");
        noise.strength = ParticleCurve(value, "noise_strength_x");
        noise.strengthY = ParticleCurve(value, "noise_strength_y");
        noise.strengthZ = ParticleCurve(value, "noise_strength_z");
        noise.separateAxes = value.Bool("noise_separate_axes");
        noise.frequency = value.Float("noise_frequency");
        noise.damping = value.Float("noise_damping");
        noise.octaveCount = value.Int("noise_octaves");
        noise.octaveMultiplier = value.Float("noise_octave_multiplier");
        noise.octaveScale = value.Float("noise_octave_scale");
        noise.quality = value.Int("noise_quality");
        noise.scrollSpeed = ParticleCurve(value, "noise_scroll_speed");
    }

    private static Vector3 ParticleVector(JsonElement value, string name)
    {
        var v = value.Floats(name);
        return new Vector3(v[0], v[1], v[2]);
    }

    /// <summary>The plan lists the upper value first. Every value is kept whatever the mode, so a script that changes the
    /// mode reads the authored ones, except an unused curve with an infinity mode the loader does not know, which is left out.
    /// One constant is the upper value, and the upper scalar scales both curves.</summary>
    private static ParticleSystem.MinMaxCurve ParticleCurve(JsonElement owner, string name)
    {
        var value = owner.GetProperty(name);
        var (upper, lower) = (value.Float("scalar_max"), value.Float("scalar_min"));
        var mode = ParticleMode<ParticleSystemCurveMode>(value, name);
        var (one, two) = (mode == ParticleSystemCurveMode.Curve, mode == ParticleSystemCurveMode.TwoCurves);
        return new ParticleSystem.MinMaxCurve(upper)
        {
            mode = mode,
            constantMin = lower,
            constantMax = upper,
            curveMultiplier = upper,
            curve = ParticleAnimationCurve(value.GetProperty("max_curve"), one),
            curveMin = ParticleAnimationCurve(value.GetProperty("min_curve"), two),
            curveMax = ParticleAnimationCurve(value.GetProperty("max_curve"), two),
        };
    }

    private static AnimationCurve? ParticleAnimationCurve(JsonElement value, bool used)
    {
        var (before, after) = (value.Int("pre_infinity"), value.Int("post_infinity"));
        if (!used && !(ValueReader.KnowsInfinityMode(before) && ValueReader.KnowsInfinityMode(after))) return null;
        var keys = value.GetProperty("keys").EnumerateArray()
            .Select(key => new Keyframe(key.Float("time"), key.Float("value"), key.Float("in_slope"), key.Float("out_slope"),
                key.Float("in_weight"), key.Float("out_weight")) { weightedMode = (WeightedMode)key.Int("weighted_mode") })
            .ToArray();
        return new AnimationCurve(keys)
        {
            preWrapMode = ValueReader.InfinityMode(before),
            postWrapMode = ValueReader.InfinityMode(after),
            rotationOrder = value.Int("rotation_order"),
        };
    }

    /// <summary>The plan lists the upper value first, as for curves.</summary>
    private static ParticleSystem.MinMaxGradient ParticleGradient(JsonElement owner, string name)
    {
        var value = owner.GetProperty(name);
        var upper = value.Rgba("max_color");
        return new ParticleSystem.MinMaxGradient(upper)
        {
            mode = ParticleMode<ParticleSystemGradientMode>(value, name),
            colorMin = value.Rgba("min_color"),
            colorMax = upper,
            gradient = ParticleGradientKeys(value.GetProperty("max_gradient")),
            gradientMin = ParticleGradientKeys(value.GetProperty("min_gradient")),
            gradientMax = ParticleGradientKeys(value.GetProperty("max_gradient")),
        };
    }

    private static T ParticleMode<T>(JsonElement value, string name) where T : struct, Enum
    {
        var mode = (T)Enum.ToObject(typeof(T), value.Int("mode"));
        return Enum.IsDefined(mode) ? mode : throw new SceneLoadException($"{name}: unknown {typeof(T).Name} {value.Int("mode")}");
    }

    /// <summary>Entry N of <c>colors</c> holds color key N's rgb and alpha key N's alpha. Times are fractions of 65535.</summary>
    private static Gradient ParticleGradientKeys(JsonElement value)
    {
        var colorCount = value.Int("color_key_count");
        var alphaCount = value.Int("alpha_key_count");
        if (colorCount is < 0 or > Gradient.MaxKeys || alphaCount is < 0 or > Gradient.MaxKeys)
            throw new SceneLoadException($"a gradient has at most {Gradient.MaxKeys} keys of each kind, not {colorCount} and {alphaCount}");
        var colors = value.GetProperty("colors");
        var colorTimes = value.Floats("color_times");
        var alphaTimes = value.Floats("alpha_times");
        var colorKeys = Enumerable.Range(0, colorCount)
            .Select(i => new GradientColorKey(new Color(colors[i][0].GetSingle(), colors[i][1].GetSingle(), colors[i][2].GetSingle(), 1f),
                colorTimes[i] / 65535f))
            .ToArray();
        var alphaKeys = Enumerable.Range(0, alphaCount)
            .Select(i => new GradientAlphaKey(colors[i][3].GetSingle(), alphaTimes[i] / 65535f))
            .ToArray();
        var gradient = new Gradient { mode = (GradientMode)value.Int("mode"), colorSpace = (ColorSpace)value.Int("color_space") };
        gradient.SetKeys(colorKeys, alphaKeys);
        return gradient;
    }
}
