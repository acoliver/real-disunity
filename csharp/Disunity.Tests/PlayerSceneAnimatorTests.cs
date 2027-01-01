using System.Text.Json.Nodes;
using Disunity.Hosting;
using UnityEngine;

/// <summary>A scene plan's animators build with the controllers it holds: clips, a base
/// controller and an override controller plan dependency-first, so two animators that name one
/// override get one object, and each animator starts from the base controller's parameter
/// defaults. The plan is synthetic JSON, as a scene plan names its assets by index.</summary>
internal static class PlayerSceneAnimatorTests
{
    private static JsonArray Floats(params float[] values) =>
        new(values.Select(v => (JsonNode)JsonValue.Create(v)!).ToArray());

    private static JsonObject AnimatorPlan(JsonNode? controller, bool enabled) => new()
    {
        ["type"] = "Animator", ["enabled"] = enabled, ["controller"] = controller,
        ["culling_mode"] = 2, ["update_mode"] = 1, ["apply_root_motion"] = true,
        ["linear_velocity_blending"] = false, ["stabilize_feet"] = true,
        ["keep_state_on_disable"] = true, ["write_defaults_on_disable"] = false,
    };

    private static JsonObject Object(string name, JsonNode animator) => new()
    {
        ["name"] = name, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null,
        ["template"] = false, ["position"] = Floats(0, 0, 0), ["rotation"] = Floats(0, 0, 0, 1),
        ["scale"] = Floats(1, 1, 1), ["rect"] = null, ["components"] = new JsonArray(animator),
    };

    private static JsonObject Parameter(string name, int hash, string type, JsonNode value) => new()
    {
        ["name"] = name, ["name_hash"] = hash, ["type"] = type, ["default"] = value,
    };

    private static JsonArray Parameters() => new(
        Parameter("Stride", -1913438663, "Int", -7), Parameter("Alert", -700683835, "Bool", true),
        Parameter("Pace", -799744998, "Float", 0.625f), Parameter("Blink", -201737511, "Trigger", false));

    private static JsonObject Pair(int original, JsonNode? replacement) =>
        new() { ["original"] = original, ["replacement"] = replacement };

    /// <summary>Assets in dependency order: 0 Walk, 1 WalkNets, 2 Idle, 3 the base controller,
    /// 4 the override controller. Hero and Twin both name the override.</summary>
    private static string ScenePlan() => new JsonObject
    {
        ["scene"] = "level0",
        ["objects"] = new JsonArray(Object("Hero", AnimatorPlan(4, enabled: false)), Object("Twin", AnimatorPlan(4, enabled: true))),
        ["assets"] = new JsonArray
        {
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "Walk" },
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "WalkNets" },
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "Idle" },
            new JsonObject
            {
                ["type"] = "AnimatorController", ["name"] = "Base",
                ["clips"] = new JsonArray(0, 2), ["parameters"] = Parameters(),
            },
            new JsonObject
            {
                ["type"] = "AnimatorOverrideController", ["name"] = "Nets Animator", ["base_controller"] = 3,
                ["overrides"] = new JsonArray(Pair(0, 1), Pair(2, null)),
            },
        },
        ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(), ["fonts"] = new JsonArray(),
        ["axes"] = new JsonArray(), ["differences"] = new JsonArray(),
    }.ToJsonString();

    private static LoadedScene Load(string plan) =>
        DisunityHost.LoadScene(plan, new SceneLoadOptions(typeof(PlayerSceneAnimatorTests).Assembly, _ => []));

    private sealed class ScriptController(AnimationClip clip) : RuntimeAnimatorController
    {
        public override AnimationClip[] animationClips => [clip];
    }

    private static void CheckReplacement(Animator animator)
    {
        var imported = animator.runtimeAnimatorController;
        Expect.That(animator.GetCurrentAnimatorClipInfoCount(0) == 0
            && animator.GetCurrentAnimatorStateInfo(0).fullPathHash == 0,
            "a name-only plan supplies no playback state");
        var clip = new AnimationClip { name = "Rest" };
        var current = new ScriptController(clip);
        animator.runtimeAnimatorController = current;
        Expect.That(animator.GetCurrentAnimatorClipInfo(0).Single().clip == clip,
            "the script controller starts in its first state");
        var invalid = new AnimationClip { name = "Invalid", frameRate = 0f };
        var replacement = new ScriptController(invalid);
        var warnings = AnimationTests.Warnings(() => animator.runtimeAnimatorController = replacement);
        Expect.That(warnings.Count == 1 && warnings[0].Contains("runtimeAnimatorController"),
            "a rejected controller assignment warns once");
        Expect.That(ReferenceEquals(animator.runtimeAnimatorController, current)
            && animator.GetCurrentAnimatorClipInfoCount(0) == 1
            && animator.GetCurrentAnimatorClipInfo(0).Single().clip == clip,
            "a rejected change keeps the previous controller and its playback");
        invalid.frameRate = 60f;
        animator.runtimeAnimatorController = replacement;
        Expect.That(animator.GetCurrentAnimatorClipInfo(0).Single().clip == invalid,
            "the corrected controller can be assigned again");
        animator.runtimeAnimatorController = imported;
        Expect.That(animator.GetCurrentAnimatorClipInfoCount(0) == 0 && animator.GetInteger("Stride") == -7,
            "a name-only controller stops playback and restores parameter defaults");
    }

    [ManagedTest("PlayerSceneAnimatorTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 282)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            using var loaded = Load(ScenePlan());
            var hero = loaded.Objects[0].GetComponent<Animator>()!;
            var twin = loaded.Objects[1].GetComponent<Animator>()!;
            Expect.That(hero.runtimeAnimatorController is AnimatorOverrideController, "the scene animator holds an override controller");
            Expect.That(ReferenceEquals(hero.runtimeAnimatorController, twin.runtimeAnimatorController),
                "two scene animators that name one override get one object");
            var overrides = (AnimatorOverrideController)hero.runtimeAnimatorController!;
            Expect.Equal("Nets Animator", overrides.name, "the override keeps its planned name");
            Expect.Sequence(new[] { "WalkNets", "Idle" }, overrides.animationClips.Select(c => c.name),
                "the override resolves its replacement and keeps the original with no replacement");
            Expect.Equal(2, overrides.overridesCount, "one slot per clip of the base");
            Expect.That(!hero.enabled && twin.enabled, "each animator keeps its planned enabled flag");
            Expect.That(overrides.runtimeAnimatorController is not null
                && overrides.runtimeAnimatorController.name == "Base", "the override resolves its base controller");
            Expect.Sequence(new[] { "Walk", "Idle" }, overrides.runtimeAnimatorController!.animationClips.Select(c => c.name),
                "the base controller lists its clips in order");
            Expect.Equal(-7, hero.GetInteger("Stride"), "an animator starts from the base controller's int default");
            Expect.That(hero.GetBool("Alert"), "an animator starts from the base controller's bool default");
            Expect.Equal(0.625f, hero.GetFloat("Pace"), "an animator starts from the base controller's float default");
            Expect.Equal(4, hero.parameterCount, "the override exposes the base controller's parameters");
            hero.SetInteger("Stride", 42);
            Expect.Equal(-7, twin.GetInteger("Stride"), "each animator keeps its own parameter values");
            CheckReplacement(twin);
            Console.WriteLine("PASS: a scene plan builds shared override controllers with parameter defaults");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
}
