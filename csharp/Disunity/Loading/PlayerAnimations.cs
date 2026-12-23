using System.Text.Json;
using UnityEngine;

namespace Disunity.Hosting;

/// <summary>Builds clips, controllers and override controllers from a resource or scene
/// plan. A controller lists clips and ordered parameter definitions (name, name_hash, type
/// and default). An override controller inherits its base's parameters and replaces clips with
/// complete pairs. Scene plans keep dependencies before the assets that name them, so a scene
/// load resolves each index from the assets already built.</summary>
internal static class PlayerAnimations
{
    public static AnimationClip Clip(JsonElement plan) => new() { name = plan.Str("name") };

    /// <summary>Builds the controller. <paramref name="resolve"/> gives the built object of a planned asset index.</summary>
    public static RuntimeAnimatorController Controller(JsonElement plan, Func<int, UnityEngine.Object> resolve)
    {
        var clips = plan.GetProperty("clips").EnumerateArray()
            .Where(clip => clip.ValueKind == JsonValueKind.Number)
            .Select(clip => (AnimationClip)resolve(clip.GetInt32()))
            .ToArray();
        var definitions = plan.GetProperty("parameters").EnumerateArray().Select(Parameter).ToArray();
        return new PlannedAnimatorController(clips, definitions) { name = plan.Str("name") };
    }

    private static AnimatorControllerParameter Parameter(JsonElement plan)
    {
        var type = plan.Str("type") switch
        {
            "Float" => AnimatorControllerParameterType.Float,
            "Int" => AnimatorControllerParameterType.Int,
            "Bool" => AnimatorControllerParameterType.Bool,
            "Trigger" => AnimatorControllerParameterType.Trigger,
            var unknown => throw new InvalidDataException($"Unknown animator parameter type '{unknown}'"),
        };
        var parameter = new AnimatorControllerParameter(plan.Str("name"), plan.GetProperty("name_hash").GetInt32(), type);
        var value = plan.GetProperty("default");
        switch (type)
        {
            case AnimatorControllerParameterType.Float: parameter.defaultFloat = value.GetSingle(); break;
            case AnimatorControllerParameterType.Int: parameter.defaultInt = value.GetInt32(); break;
            default: parameter.defaultBool = value.GetBoolean(); break;
        }
        return parameter;
    }

    public static AnimatorOverrideController Overrides(JsonElement plan, Func<int, UnityEngine.Object> resolve)
    {
        var controller = new AnimatorOverrideController { name = plan.Str("name") };
        if (plan.Index("base_controller") is { } baseIndex) controller.runtimeAnimatorController = (RuntimeAnimatorController)resolve(baseIndex);
        foreach (var pair in plan.GetProperty("overrides").EnumerateArray())
            if (pair.Index("original") is { } original && pair.Index("replacement") is { } replacement)
                controller[(AnimationClip)resolve(original)] = (AnimationClip)resolve(replacement);
        return controller;
    }
}
