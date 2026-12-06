using System.Text.Json.Nodes;
using UnityEngine;

/// <summary>Animators a player's resource plan holds: an animator builds with its settings and its planned controller,
/// controllers list their clips, an override controller replaces some of its base's clips, and each planned object is shared.</summary>
internal static class PlayerAnimatorTests
{
    [ManagedTest("PlayerAnimatorTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 82)]
    public static void Run()
    {
        PlanHarness.WithPlan(WritePlan, () =>
        {
            ControllersListTheirClips();
            AnOverrideControllerReplacesClipsOfItsBase();
            AnAnimatorBuildsWithItsSettingsAndItsController();
            AnimatorsThatNameOneControllerShareIt();
            AnAnimatorWithoutAControllerHasNone();
            ClonesKeepTheControllerAndTheEnabledState();
            ParameterChecks();
        });
    }

    private static JsonArray Floats(params float[] values) => new(values.Select(v => (JsonNode)JsonValue.Create(v)!).ToArray());

    private static JsonObject Obj(string name, JsonNode component) => new()
    {
        ["name"] = name, ["tag"] = "Untagged", ["layer"] = 0, ["active"] = true, ["parent"] = null, ["template"] = true,
        ["position"] = Floats(0, 0, 0), ["rotation"] = Floats(0, 0, 0, 1), ["scale"] = Floats(1, 1, 1), ["rect"] = null,
        ["components"] = new JsonArray(component),
    };

    private static JsonObject AnimatorPlan(JsonNode? controller, bool enabled) => new()
    {
        ["type"] = "Animator", ["enabled"] = enabled, ["controller"] = controller, ["culling_mode"] = 2, ["update_mode"] = 1,
        ["apply_root_motion"] = true, ["linear_velocity_blending"] = false, ["stabilize_feet"] = true,
        ["keep_state_on_disable"] = true, ["write_defaults_on_disable"] = false,
    };

    private static void SavePrefab(string directory, string file, string name, JsonNode animator)
    {
        var plan = new JsonObject
        {
            ["scene"] = name, ["objects"] = new JsonArray(Obj(name, animator)),
            ["assets"] = new JsonArray(), ["sprites"] = new JsonArray(), ["textures"] = new JsonArray(), ["fonts"] = new JsonArray(), ["axes"] = new JsonArray(),
        };
        File.WriteAllText(Path.Combine(directory, file), plan.ToJsonString());
    }

    private static JsonObject Pair(int original, JsonNode? replacement) => new() { ["original"] = original, ["replacement"] = replacement };

    /// <summary>Assets: 0 the override controller, 1 its base, 2 to 4 the clips, 5 to 7 the prefabs, 8 a controller with a gap in its clip list.</summary>
    private static string WritePlan(string directory)
    {
        SavePrefab(directory, "unit.json", "Unit", AnimatorPlan(0, enabled: false));
        SavePrefab(directory, "twin.json", "Twin", AnimatorPlan(0, enabled: true));
        SavePrefab(directory, "bare.json", "Bare", AnimatorPlan(null, enabled: true));
        var assets = new JsonArray
        {
            new JsonObject
            {
                ["type"] = "AnimatorOverrideController", ["name"] = "Nets Animator", ["base_controller"] = 1,
                ["overrides"] = new JsonArray(Pair(2, 3), Pair(4, null)),
            },
            ControllerPlan("Base", new JsonArray(2, 4), Parameters(-7)),
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "Walk" },
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "WalkNets" },
            new JsonObject { ["type"] = "AnimationClip", ["name"] = "Idle" },
            new JsonObject { ["type"] = "Prefab", ["name"] = "Unit", ["plan"] = "unit.json" },
            new JsonObject { ["type"] = "Prefab", ["name"] = "Twin", ["plan"] = "twin.json" },
            new JsonObject { ["type"] = "Prefab", ["name"] = "Bare", ["plan"] = "bare.json" },
            ControllerPlan("Gappy", new JsonArray(2, null, 4), Parameters(21)),
        };
        string[] paths = ["controllers/nets", "controllers/base", "clips/walk", "clips/walknets", "clips/idle", "prefabs/unit", "prefabs/twin", "prefabs/bare", "controllers/gappy"];
        string[] classes = ["AnimatorOverrideController", "AnimatorController", "AnimationClip", "AnimationClip", "AnimationClip", "GameObject", "GameObject", "GameObject", "AnimatorController"];
        var entries = new JsonArray(paths.Select((path, i) => (JsonNode)new JsonObject { ["path"] = path, ["class"] = classes[i], ["asset"] = i }).ToArray());
        return PlanHarness.WriteJson(directory, entries, assets);
    }

    private static JsonObject ControllerPlan(string name, JsonArray clips, JsonArray parameters) => new()
    {
        ["type"] = "AnimatorController", ["name"] = name, ["clips"] = clips, ["parameters"] = parameters,
    };

    private static JsonObject Parameter(string name, int hash, string type, JsonNode value) => new()
    {
        ["name"] = name, ["name_hash"] = hash, ["type"] = type, ["default"] = value,
    };

    private static JsonArray Parameters(int stride) => new(
        Parameter("Stride", -1913438663, "Int", stride), Parameter("Alert", -700683835, "Bool", true),
        Parameter("Pace", -799744998, "Float", 0.625f), Parameter("Blink", -201737511, "Trigger", false));

    private static string[] Names(AnimationClip[] clips) => clips.Select(c => c.name).ToArray();

    private static void ControllersListTheirClips()
    {
        var controller = Resources.Load<RuntimeAnimatorController>("controllers/base")!;
        Expect.Sequence(new[] { "Walk", "Idle" }, Names(controller.animationClips), "a controller lists its planned clips in order");
        Expect.That(ReferenceEquals(controller.animationClips[0], Resources.Load<AnimationClip>("clips/walk")), "the listed clip is the planned clip");
        var copy = controller.animationClips;
        copy[0] = null!;
        Expect.Equal("Walk", controller.animationClips[0].name, "animationClips hands out a copy of the list");
        var gappy = Resources.Load<RuntimeAnimatorController>("controllers/gappy")!;
        Expect.Sequence(new[] { "Walk", "Idle" }, Names(gappy.animationClips), "a clip the plan could not hold is left out of the list");
        Console.WriteLine("PASS: a planned animator controller lists its clips");
    }

    private static void AnOverrideControllerReplacesClipsOfItsBase()
    {
        var overrides = Resources.Load<AnimatorOverrideController>("controllers/nets")!;
        Expect.Equal("Nets Animator", overrides.name, "the override controller has its planned name");
        Expect.That(ReferenceEquals(overrides.runtimeAnimatorController, Resources.Load<RuntimeAnimatorController>("controllers/base")), "its base is the planned base controller");
        Expect.Sequence(new[] { "WalkNets", "Idle" }, Names(overrides.animationClips), "an override replaces its original and a null override keeps the original");
        Expect.Equal(2, overrides.overridesCount, "one slot per clip of the base");
        Console.WriteLine("PASS: a planned override controller replaces the clips of its base and keeps the rest");
    }

    private static void AnAnimatorBuildsWithItsSettingsAndItsController()
    {
        var animator = Resources.Load<GameObject>("prefabs/unit")!.GetComponent<Animator>()!;
        Expect.That(!animator.enabled, "the planned enabled flag");
        Expect.That(ReferenceEquals(animator.runtimeAnimatorController, Resources.Load<AnimatorOverrideController>("controllers/nets")), "the planned controller");
        Expect.Equal(AnimatorCullingMode.CullCompletely, animator.cullingMode, "culling mode");
        Expect.Equal(AnimatorUpdateMode.Fixed, animator.updateMode, "update mode");
        Expect.That(animator.applyRootMotion && !animator.linearVelocityBlending && animator.stabilizeFeet, "root motion flags");
        Expect.That(animator.keepAnimatorStateOnDisable && !animator.writeDefaultValuesOnDisable, "disable flags");
        Expect.Equal(0, animator.layerCount, "no playback state: the engine plays no animation");
        Console.WriteLine("PASS: a planned animator has its settings and its planned controller");
    }

    private static void AnimatorsThatNameOneControllerShareIt()
    {
        var unit = Resources.Load<GameObject>("prefabs/unit")!.GetComponent<Animator>()!;
        var twin = Resources.Load<GameObject>("prefabs/twin")!.GetComponent<Animator>()!;
        Expect.That(unit.runtimeAnimatorController is not null && ReferenceEquals(unit.runtimeAnimatorController, twin.runtimeAnimatorController), "two animators that name one controller get one object");
        Console.WriteLine("PASS: animators that name one planned controller share it");
    }

    private static void AnAnimatorWithoutAControllerHasNone()
    {
        var bare = Resources.Load<GameObject>("prefabs/bare")!.GetComponent<Animator>()!;
        Expect.That(bare.runtimeAnimatorController is null && bare.enabled, "an animator without a controller has none");
        Console.WriteLine("PASS: an animator without a planned controller has none");
    }

    private static void ClonesKeepTheControllerAndTheEnabledState()
    {
        var clone = UnityEngine.Object.Instantiate(Resources.Load<GameObject>("prefabs/unit")!);
        var animator = clone.GetComponent<Animator>()!;
        Expect.That(animator is not null && !animator.enabled, "a clone keeps the enabled flag");
        Expect.That(ReferenceEquals(animator!.runtimeAnimatorController, Resources.Load<AnimatorOverrideController>("controllers/nets")), "a clone shares the planned controller");
        Expect.Equal(AnimatorCullingMode.CullCompletely, animator.cullingMode, "a clone keeps the culling mode");
        Console.WriteLine("PASS: clones keep the planned controller and settings");
    }

    private static void ParameterChecks()
    {
        var failures = new List<Exception>();
        foreach (Action test in new Action[] { ListsParameterCopies, ParameterValuesRoundTrip, AnimatorsHaveIndependentDefaults,
                     TriggerCommandsAreAccepted, InvalidParameterCommandsWarn, ControllerChangesResetValues, OverridesExposeBaseParameters,
                     AnimatorsReuseTheirControllersParameterTable, LargeParameterTableRoundTrips, DuplicateKeysKeepFirstMatchingType })
        {
            try { test(); Console.WriteLine($"PASS: {test.Method.Name}"); }
            catch (Exception error) { failures.Add(new InvalidOperationException(test.Method.Name, error)); }
        }
        if (failures.Count != 0) throw new AggregateException(failures);
    }

    private static Animator WithController(string path = "controllers/base") => new()
    {
        runtimeAnimatorController = Resources.Load<RuntimeAnimatorController>(path)!,
    };

    private static void ListsParameterCopies()
    {
        var animator = WithController();
        Expect.Equal(4, animator.parameterCount, "planned parameter count");
        var definitions = animator.parameters;
        Expect.Sequence(new[] { "Stride", "Alert", "Pace", "Blink" }, definitions.Select(p => p.name), "serialized names in order");
        Expect.Sequence(new[] { -1913438663, -700683835, -799744998, -201737511 }, definitions.Select(p => p.nameHash), "serialized hashes");
        Expect.Sequence(new[] { AnimatorControllerParameterType.Int, AnimatorControllerParameterType.Bool,
            AnimatorControllerParameterType.Float, AnimatorControllerParameterType.Trigger }, definitions.Select(p => p.type), "parameter types");
        Expect.Equal(-7, definitions[0].defaultInt, "int default metadata");
        Expect.Equal(true, definitions[1].defaultBool, "bool default metadata");
        Expect.Equal(0.625f, definitions[2].defaultFloat, "float default metadata");
        Expect.Equal(false, definitions[3].defaultBool, "trigger default metadata");
        definitions[0].defaultInt = 88;
        definitions[1] = new AnimatorControllerParameter();
        animator.GetParameter(2).defaultFloat = 9f;
        Expect.Equal(-7, animator.GetParameter(0).defaultInt, "parameters copies its entries");
        Expect.Equal("Alert", animator.parameters[1].name, "parameters copies its array");
        Expect.Equal(0.625f, animator.GetParameter(2).defaultFloat, "GetParameter returns a copy");
        Expect.Throws<IndexOutOfRangeException>(() => animator.GetParameter(-1), "negative parameter index");
        Expect.Throws<IndexOutOfRangeException>(() => animator.GetParameter(4), "index one past the end");
    }

    private static void ParameterValuesRoundTrip()
    {
        var animator = WithController();
        int stride = Animator.StringToHash("Stride"), alert = Animator.StringToHash("Alert"), pace = Animator.StringToHash("Pace");
        animator.SetInteger("Stride", 42);
        Expect.Equal(42, animator.GetInteger(stride), "int write by name, read by id");
        animator.SetInteger(stride, -18);
        Expect.Equal(-18, animator.GetInteger("Stride"), "int write by id, read by name");
        animator.SetBool("Alert", true);
        Expect.Equal(true, animator.GetBool(alert), "bool write by name, read by id");
        animator.SetBool(alert, false);
        Expect.Equal(false, animator.GetBool("Alert"), "bool write by id, read by name");
        animator.SetFloat("Pace", -0.5f);
        Expect.Equal(-0.5f, animator.GetFloat(pace), "float write by name, read by id");
        animator.SetFloat(pace, 0.25f);
        Expect.Equal(0.25f, animator.GetFloat("Pace"), "float write by id, read by name");
        Expect.Equal(0.625f, animator.GetParameter(2).defaultFloat, "writing a live value does not change metadata");
    }

    private static void AnimatorsHaveIndependentDefaults()
    {
        var first = WithController();
        first.SetInteger("Stride", 101);
        first.SetBool("Alert", false);
        first.SetFloat("Pace", 1f);
        var second = new Animator { runtimeAnimatorController = first.runtimeAnimatorController };
        Expect.Equal(-7, second.GetInteger("Stride"), "fresh animator starts from authored int default");
        Expect.Equal(true, second.GetBool("Alert"), "fresh animator starts from authored bool default");
        Expect.Equal(0.625f, second.GetFloat("Pace"), "fresh animator starts from authored float default");
        Expect.Equal(101, first.GetInteger("Stride"), "a new animator does not reset the first");
    }

    private static void TriggerCommandsAreAccepted()
    {
        var animator = WithController();
        var hash = Animator.StringToHash("Blink");
        var warnings = AnimationTests.Warnings(() =>
        {
            animator.SetTrigger("Blink");
            animator.ResetTrigger(hash);
            animator.SetTrigger(hash);
            animator.ResetTrigger("Blink");
        });
        // Triggers have no public getter or playback consumer; a valid command is silent.
        Expect.Equal(0, warnings.Count, "trigger set and reset by name and id are accepted");
    }

    private static void InvalidParameterCommandsWarn()
    {
        var animator = WithController();
        var warnings = AnimationTests.Warnings(() =>
        {
            animator.SetInteger("Missing", 10);
            Expect.Equal(0, animator.GetInteger(123), "missing hash reads zero");
            animator.SetFloat("Stride", 3f);
            animator.SetTrigger(Animator.StringToHash("Alert"));
        });
        Expect.Equal(4, warnings.Count, "missing and mismatched parameters warn");
        foreach (var (warning, command) in warnings.Zip(new[] { "SetInteger(Missing)", "GetInteger(123)", "SetFloat(Stride)", "SetTrigger(-700683835)" }))
            Expect.That(warning.StartsWith($"Animator.{command} was ignored"), warning);
        Expect.Equal(-7, animator.GetInteger("Stride"), "mismatched write leaves the int unchanged");
        Expect.That(animator.GetBool("Alert"), "mismatched trigger leaves the bool unchanged");
        animator.logWarnings = false;
        Expect.Equal(0, AnimationTests.Warnings(() => animator.ResetTrigger("Missing")).Count, "logWarnings suppresses the warning");
    }

    private static void ControllerChangesResetValues()
    {
        var animator = WithController();
        animator.SetInteger("Stride", 101);
        animator.runtimeAnimatorController = Resources.Load<RuntimeAnimatorController>("controllers/gappy");
        Expect.Equal(21, animator.GetInteger("Stride"), "replacement controller initializes its own default");
        animator.runtimeAnimatorController = null;
        Expect.Equal(0, animator.parameterCount, "clearing the controller drops its parameters");
        animator.runtimeAnimatorController = Resources.Load<RuntimeAnimatorController>("controllers/base");
        Expect.Equal(-7, animator.GetInteger("Stride"), "restoring a controller uses defaults again");
    }

    private static void OverridesExposeBaseParameters()
    {
        var animator = WithController("controllers/nets");
        Expect.Equal(4, animator.parameterCount, "the override exposes the base controller's parameters");
        Expect.Sequence(WithController().parameters, animator.parameters, "the override inherits names, types and defaults");
        Expect.Equal(-7, animator.GetInteger("Stride"), "the base default is used through the override");
        animator.SetInteger("Stride", 42);
        Expect.Equal(42, animator.GetInteger("Stride"), "override uses the animator's current values");
    }

    private static void AnimatorsReuseTheirControllersParameterTable()
    {
        var direct = WithController();
        var first = WithController("controllers/nets");
        var second = WithController("controllers/nets");
        var table = direct.CurrentParameterTable;
        Expect.That(table is not null, "the planned controller supplies an indexed parameter table");
        Expect.That(ReferenceEquals(table, first.CurrentParameterTable) && ReferenceEquals(table, second.CurrentParameterTable),
            "the direct and both overridden animators use the same table");
        first.SetInteger("Stride", 42);
        Expect.Equal(42, first.GetInteger(Animator.StringToHash("Stride")), "shared index still selects the animator's own value");
        Expect.Equal(-7, second.GetInteger("Stride"), "the other animator's value stays independent");
        Expect.That(ReferenceEquals(table, first.CurrentParameterTable), "reads and writes reuse the same table");

        var replacement = WithController("controllers/gappy");
        ((AnimatorOverrideController)first.runtimeAnimatorController!).runtimeAnimatorController = replacement.runtimeAnimatorController;
        Expect.Equal(21, first.GetInteger("Stride"), "a base change resets live values on the next lookup");
        Expect.That(ReferenceEquals(replacement.CurrentParameterTable, first.CurrentParameterTable)
            && !ReferenceEquals(table, first.CurrentParameterTable), "a base change adopts the replacement's table");
        Expect.That(ReferenceEquals(table, direct.CurrentParameterTable), "the old base retains its own table");
    }

    private static void LargeParameterTableRoundTrips()
    {
        var definitions = Enumerable.Range(0, 200)
            .Select(i => new AnimatorControllerParameter($"Parameter{i}", 1000 + i, AnimatorControllerParameterType.Int) { defaultInt = i })
            .ToArray();
        var animator = new Animator { runtimeAnimatorController = new PlannedAnimatorController([], definitions) };
        Expect.Equal(200, animator.parameterCount, "all slots are present");
        foreach (var definition in definitions)
        {
            Expect.Equal(definition.defaultInt, animator.GetInteger(definition.nameHash), $"authored default for {definition.name}");
            animator.SetInteger(definition.name, 200 + definition.defaultInt);
        }
        foreach (var definition in definitions)
        {
            Expect.Equal(200 + definition.defaultInt, animator.GetInteger(definition.nameHash), $"write by name for {definition.name}");
            animator.SetInteger(definition.nameHash, 400 + definition.defaultInt);
        }
        foreach (var definition in definitions)
            Expect.Equal(400 + definition.defaultInt, animator.GetInteger(definition.name), $"write by hash for {definition.name}");

        var warnings = AnimationTests.Warnings(() =>
        {
            animator.SetFloat(1199, 1.5f);
            Expect.Equal(0f, animator.GetFloat("Parameter199"), "wrong type reads zero on the last slot");
            Expect.Equal(0, animator.GetInteger("parameter199"), "names use ordinal case-sensitive matching");
            Expect.Equal(0, animator.GetInteger(null!), "a null name is a missing key");
        });
        Expect.Sequence(new[] { "Animator.SetFloat(1199) was ignored: no parameter of type Float matches",
            "Animator.GetFloat(Parameter199) was ignored: no parameter of type Float matches",
            "Animator.GetInteger(parameter199) was ignored: no parameter of type Int matches",
            "Animator.GetInteger() was ignored: no parameter of type Int matches" }, warnings, "invalid lookup warnings");
        Expect.Equal(599, animator.GetInteger(1199), "mismatched write leaves the last slot unchanged");
    }

    private static void DuplicateKeysKeepFirstMatchingType()
    {
        var animator = new Animator
        {
            runtimeAnimatorController = new PlannedAnimatorController([], [
                new("Speed", 7, AnimatorControllerParameterType.Int) { defaultInt = 11 },
                new("Speed", 7, AnimatorControllerParameterType.Int) { defaultInt = 22 },
                new("Speed", 8, AnimatorControllerParameterType.Float) { defaultFloat = 0.5f },
                new("Rate", 7, AnimatorControllerParameterType.Float) { defaultFloat = 0.75f },
            ]),
        };
        Expect.Equal(11, animator.GetInteger("Speed"), "duplicate names select the first matching slot");
        Expect.Equal(11, animator.GetInteger(7), "duplicate hashes select the first matching slot");
        Expect.Equal(0.5f, animator.GetFloat("Speed"), "name lookup skips earlier slots of the wrong type");
        Expect.Equal(0.75f, animator.GetFloat(7), "hash lookup skips earlier slots of the wrong type");
    }
}
