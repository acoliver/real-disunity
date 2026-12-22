using Disunity.Hosting;
using System.Text.Json.Nodes;
using UnityEngine;

/// <summary>Animators a player's resource plan holds: an animator builds with its settings and its planned controller,
/// controllers list their clips, an override controller replaces some of its base's clips, and each planned object is shared.</summary>
internal static class PlayerAnimatorTests
{
    [ManagedTest("PlayerAnimatorTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 84)]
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
            PlaybackChecks();
        });
    }

    private static void PlaybackChecks()
    {
        var failures = new List<Exception>();
        foreach (Action test in new Action[] { AControllerWithStatesEntersItsDefaultState, PlayEntersAStateAndReportsItsClip,
                     SpeedLivesInTheWorld, RefusedCommandsWarnAndKeepTheState, ClearingTheControllerStopsPlayback,
                     APlannedControllerWithoutStatesKeepsTodaysAnswers, CliplessDefaultStateNamedJumpPlays,
                     OverrideControllerPlaysItsBaseStatesWithReplacementClips, EveryPlayOverloadReachesItsState,
                     EveryPlayInFixedTimeOverloadReachesItsState, SingleKeyCurvesHoldTheirValue,
                     LayerMinusOneQueriesLayerZero, CurrentStateReportsTheParentPathHash })
        {
            try { test(); Console.WriteLine($"PASS: {test.Method.Name}"); }
            catch (Exception error) { failures.Add(new InvalidOperationException(test.Method.Name, error)); }
        }
        if (failures.Count != 0) throw new AggregateException(failures);
    }

    private static readonly int Idle = Animator.StringToHash("Idle"), IdlePath = Animator.StringToHash("Base Layer.Idle");
    private static readonly int Walk = Animator.StringToHash("Walk"), WalkPath = Animator.StringToHash("Base Layer.Walk");

    /// <summary>A looping two-second clip moving the animator's object from x 0 to x 2,
    /// built through the managed clip API. The y and z curves span the same two seconds,
    /// so the clip's length reads 2 from their keys as well as from x.</summary>
    private static AnimationClip WalkClip()
    {
        var clip = new AnimationClip { name = "Walk", legacy = true, frameRate = 60f, wrapMode = WrapMode.Loop };
        clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        clip.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Linear(0f, 0f, 2f, 0f));
        clip.SetCurve("", typeof(Transform), "localPosition.z", AnimationCurve.Linear(0f, 0f, 2f, 0f));
        return clip;
    }

    /// <summary>An animator in the loaded world playing a controller of Idle (no clip,
    /// the default) and Walk.</summary>
    private static (Animator Animator, AnimationClip Walk) Walker()
    {
        var walk = WalkClip();
        var controller = new PlannedAnimatorController([walk], [],
            [new(null, Idle, IdlePath, 1f), new(walk, Walk, WalkPath, 1f)], defaultState: 0);
        var animator = new GameObject("Walker").AddComponent<Animator>();
        animator.runtimeAnimatorController = controller;
        return (animator, walk);
    }

    private static void AControllerWithStatesEntersItsDefaultState()
    {
        var (animator, _) = Walker();
        Expect.Equal(1, animator.layerCount, "one layer");
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Idle && state.fullPathHash == IdlePath && state.IsName("Idle") && state.IsName("Base Layer.Idle"), "the default state is current");
        Expect.Equal(0f, state.normalizedTime, "the default state starts at time 0");
        Expect.Equal(0, animator.GetCurrentAnimatorClipInfo(0).Length, "a state without a clip reports none");
        Expect.That(animator.HasState(0, Walk) && animator.HasState(0, WalkPath) && animator.HasState(-1, Idle), "states by short name and full path");
        Expect.That(!animator.HasState(0, Animator.StringToHash("Run")), "a state the controller does not have");
    }

    private static void PlayEntersAStateAndReportsItsClip()
    {
        var (animator, walk) = Walker();
        animator.Play("Walk");
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Walk && state.length == 2f && state.loop && state.speed == 1f && state.speedMultiplier == 1f, "Play enters the named state");
        Expect.Equal(0f, state.normalizedTime, "Play without a time starts at 0");
        var clips = animator.GetCurrentAnimatorClipInfo(0);
        Expect.That(clips.Length == 1 && ReferenceEquals(clips[0].clip, walk) && clips[0].weight == 1f, "the state's clip at full weight");
        Expect.Equal(1, animator.GetCurrentAnimatorClipInfoCount(0), "one current clip");
        var list = new List<AnimatorClipInfo> { default, default };
        animator.GetCurrentAnimatorClipInfo(0, list);
        Expect.That(list.Count == 1 && ReferenceEquals(list[0].clip, walk), "the list overload holds the same clip");

        animator.Play(Idle, 0);
        Expect.Equal(Idle, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "Play by hash");
        animator.Play("Base Layer.Walk", 0, 0.5f);
        Expect.Equal(0.5f, animator.GetCurrentAnimatorStateInfo(0).normalizedTime, "Play at a normalized time, by full path");
        DisunityHost.Step(0);
        Expect.That(Math.Abs(animator.transform.localPosition.x - 1f) < 1e-4f, $"the clip moves the object halfway: {animator.transform.localPosition.x}");
        animator.PlayInFixedTime("Walk", 0, 0.5f);
        Expect.Equal(0.25f, animator.GetCurrentAnimatorStateInfo(0).normalizedTime, "PlayInFixedTime takes seconds");
        animator.PlayInFixedTime(Idle);
        Expect.That(animator.GetCurrentAnimatorStateInfo(0).shortNameHash == Idle && animator.GetCurrentAnimatorStateInfo(0).normalizedTime == 0f, "PlayInFixedTime without a time starts at 0");
    }

    private static void SpeedLivesInTheWorld()
    {
        var (animator, _) = Walker();
        Expect.Equal(1f, animator.speed, "speed starts at 1");
        animator.Play("Walk");
        animator.speed = 0f;
        Expect.Equal(0f, animator.speed, "speed reads back");
        DisunityHost.Step(0.1f);
        Expect.Equal(0f, animator.GetCurrentAnimatorStateInfo(0).normalizedTime, "speed 0 pauses the animator");
        animator.speed = 2f;
        DisunityHost.Step(0.1f);
        Expect.That(animator.GetCurrentAnimatorStateInfo(0).normalizedTime > 0f, "a running animator advances");
        var clone = UnityEngine.Object.Instantiate(animator.gameObject).GetComponent<Animator>()!;
        Expect.Equal(2f, clone.speed, "a clone keeps the speed");
        Expect.That(ReferenceEquals(clone.runtimeAnimatorController, animator.runtimeAnimatorController), "a clone keeps the controller");
    }

    private static void RefusedCommandsWarnAndKeepTheState()
    {
        var (animator, _) = Walker();
        animator.Play("Walk", 0, 0.25f);
        var warnings = AnimationTests.Warnings(() =>
        {
            animator.Play("Run");
            animator.Play(Walk, 3);
            animator.PlayInFixedTime("Walk", 0, float.NaN);
        });
        Expect.Equal(3, warnings.Count, $"each refused command warns: {string.Join("|", warnings)}");
        foreach (var (warning, command) in warnings.Zip(new[] { "Play(Run)", $"Play({Walk})", "PlayInFixedTime(Walk)" }))
            Expect.That(warning.StartsWith($"Animator.{command} was ignored"), warning);
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Walk && state.normalizedTime == 0.25f, "a refused command leaves the state");
        animator.logWarnings = false;
        Expect.Equal(0, AnimationTests.Warnings(() => animator.Play("Run")).Count, "logWarnings silences a refusal");
    }

    private static void ClearingTheControllerStopsPlayback()
    {
        var (animator, _) = Walker();
        animator.runtimeAnimatorController = null;
        Expect.Equal(0, animator.layerCount, "no controller, no layer");
        Expect.Equal(0, animator.GetCurrentAnimatorStateInfo(0).fullPathHash, "no current state");
        Expect.That(animator.GetCurrentAnimatorClipInfo(0).Length == 0 && !animator.HasState(0, Walk), "no clips or states");
    }

    private static void APlannedControllerWithoutStatesKeepsTodaysAnswers()
    {
        var animator = UnityEngine.Object.Instantiate(Resources.Load<GameObject>("prefabs/twin")!).GetComponent<Animator>()!;
        Expect.Equal(0, animator.layerCount, "a name-only imported controller stays at 0");
        var warnings = AnimationTests.Warnings(() => animator.Play("Walk"));
        Expect.That(warnings.Count == 1 && warnings[0].StartsWith("Animator.Play(Walk) was ignored"), $"Play is ignored: {string.Join("|", warnings)}");
        Expect.Equal(0, animator.GetCurrentAnimatorStateInfo(0).fullPathHash, "no current state");
        Expect.That(animator.GetCurrentAnimatorClipInfo(0).Length == 0 && !animator.HasState(0, Walk), "no clips or states");
        animator.speed = 0.5f;
        Expect.Equal(0.5f, animator.speed, "speed still round trips");
    }

    private static void CliplessDefaultStateNamedJumpPlays()
    {
        var walk = WalkClip();
        var controller = new PlannedAnimatorController([walk], [],
            [new(null, Animator.StringToHash("Jump"), Animator.StringToHash("Base Layer.Jump"), 1f),
             new(walk, Walk, WalkPath, 1f)], defaultState: 0);
        var animator = new GameObject("Jumper").AddComponent<Animator>();
        var warnings = AnimationTests.Warnings(() => animator.runtimeAnimatorController = controller);
        Expect.Equal(0, warnings.Count, $"assigning a Jump default warns nothing: {string.Join("|", warnings)}");
        Expect.Equal(1, animator.layerCount, "the Jump controller has a layer");
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.IsName("Jump") && state.IsName("Base Layer.Jump"), "the default state is Jump");
        Expect.That(animator.HasState(0, Animator.StringToHash("Jump"))
            && animator.HasState(0, Animator.StringToHash("Base Layer.Jump"))
            && animator.HasState(0, Walk), "HasState answers for Jump and Walk");
        var playWarnings = AnimationTests.Warnings(() => animator.Play("Jump"));
        Expect.Equal(0, playWarnings.Count, $"Play(Jump) does not warn: {string.Join("|", playWarnings)}");
        Expect.That(animator.GetCurrentAnimatorStateInfo(0).IsName("Jump"), "Play(Jump) enters Jump");
    }

    private static void OverrideControllerPlaysItsBaseStatesWithReplacementClips()
    {
        var walk = WalkClip();
        var baseController = new PlannedAnimatorController([walk], [],
            [new(null, Idle, IdlePath, 1f), new(walk, Walk, WalkPath, 2f)], defaultState: 0);
        var replacement = new AnimationClip { name = "ReplacementWalk", legacy = true, frameRate = 60f, wrapMode = WrapMode.Loop };
        replacement.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 4f));
        replacement.SetCurve("", typeof(Transform), "localPosition.y", AnimationCurve.Linear(0f, 0f, 2f, 0f));
        replacement.SetCurve("", typeof(Transform), "localPosition.z", AnimationCurve.Linear(0f, 0f, 2f, 0f));
        var overrides = new AnimatorOverrideController(baseController);
        overrides[walk] = replacement;
        var animator = new GameObject("Overridden").AddComponent<Animator>();
        var warnings = AnimationTests.Warnings(() => animator.runtimeAnimatorController = overrides);
        Expect.Equal(0, warnings.Count, $"assigning the override warns nothing: {string.Join("|", warnings)}");
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.IsName("Idle") && state.IsName("Base Layer.Idle"), "the default state is the clipless Idle");
        Expect.Equal(0, animator.GetCurrentAnimatorClipInfo(0).Length, "the clipless default reports no clip");
        Expect.That(animator.HasState(0, Idle) && animator.HasState(0, IdlePath)
            && animator.HasState(0, Walk) && animator.HasState(0, WalkPath), "HasState answers for both states");
        animator.Play("Walk");
        var clips = animator.GetCurrentAnimatorClipInfo(0);
        Expect.That(clips.Length == 1 && ReferenceEquals(clips[0].clip, replacement), "Play(Walk) reports the replacement clip");
        Expect.Equal(2f, animator.GetCurrentAnimatorStateInfo(0).speed, "the base state speed survives the override");
    }

    private static void EveryPlayOverloadReachesItsState()
    {
        var (animator, _) = Walker();
        animator.Play("Idle");
        Expect.Equal(Idle, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "Play(name)");
        animator.Play("Walk", 0);
        Expect.Equal(Walk, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "Play(name, layer)");
        animator.Play("Base Layer.Idle", 0, 0.5f);
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Idle && state.normalizedTime == 0f, "Play(name, layer, time) by full path");
        animator.Play(Walk);
        Expect.Equal(Walk, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "Play(hash)");
        animator.Play(Idle, 0);
        Expect.Equal(Idle, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "Play(hash, layer)");
        animator.Play(WalkPath, 0, 0.5f);
        state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Walk && state.normalizedTime == 0.5f, "Play(hash, layer, time) by full-path hash");
    }

    private static void EveryPlayInFixedTimeOverloadReachesItsState()
    {
        var (animator, _) = Walker();
        animator.PlayInFixedTime("Idle");
        Expect.Equal(Idle, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "PlayInFixedTime(name)");
        animator.PlayInFixedTime("Walk", 0);
        Expect.Equal(Walk, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "PlayInFixedTime(name, layer)");
        animator.PlayInFixedTime("Base Layer.Idle", 0, 1f);
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Idle && state.normalizedTime == 0f, "PlayInFixedTime(name, layer, seconds) by full path");
        animator.PlayInFixedTime(Walk);
        Expect.Equal(Walk, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "PlayInFixedTime(hash)");
        animator.PlayInFixedTime(Idle, 0);
        Expect.Equal(Idle, animator.GetCurrentAnimatorStateInfo(0).shortNameHash, "PlayInFixedTime(hash, layer)");
        animator.PlayInFixedTime(WalkPath, 0, 1f);
        state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.That(state.shortNameHash == Walk && state.normalizedTime == 0.5f, "PlayInFixedTime(hash, layer, seconds) by full-path hash");
    }

    private static void SingleKeyCurvesHoldTheirValue()
    {
        var clip = new AnimationClip { name = "SingleKey", legacy = true, frameRate = 60f, wrapMode = WrapMode.Loop };
        clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        clip.SetCurve("", typeof(Transform), "localPosition.y", new AnimationCurve(new Keyframe(0f, 3f)));
        clip.SetCurve("", typeof(Transform), "localPosition.z", new AnimationCurve(new Keyframe(0f, -1f)));
        Expect.Equal(2f, clip.length, "the length spans the x curve's keys");
        var controller = new PlannedAnimatorController([clip], [],
            [new(clip, Animator.StringToHash("SingleKey"), Animator.StringToHash("Base Layer.SingleKey"), 1f)], defaultState: 0);
        var animator = new GameObject("SingleKey").AddComponent<Animator>();
        animator.runtimeAnimatorController = controller;
        animator.Play("SingleKey");
        DisunityHost.Step(0f);
        DisunityHost.Step(1f / 3f);
        DisunityHost.Step(1f / 6f);
        var position = animator.transform.localPosition;
        Expect.That(Math.Abs(position.x - 0.5f) < 1e-4f, $"x advances half a second: {position.x}");
        Expect.That(Math.Abs(position.y - 3f) < 1e-4f, $"a single-key y curve holds its value: {position.y}");
        Expect.That(Math.Abs(position.z + 1f) < 1e-4f, $"a single-key z curve holds its value: {position.z}");
    }

    private static JsonArray Floats(params float[] values) => new(values.Select(v => (JsonNode)JsonValue.Create(v)!).ToArray());

    private static void LayerMinusOneQueriesLayerZero()
    {
        var (animator, _) = Walker();
        Expect.That(animator.HasState(-1, Walk) && animator.HasState(-1, Idle), "HasState at layer -1 selects layer 0");
        animator.Play("Walk", -1);
        var state = animator.GetCurrentAnimatorStateInfo(-1);
        Expect.That(state.shortNameHash == Walk && state.fullPathHash == WalkPath, "GetCurrentAnimatorStateInfo at layer -1 selects layer 0");
        Expect.Equal(1, animator.GetCurrentAnimatorClipInfoCount(-1), "GetCurrentAnimatorClipInfoCount at layer -1 selects layer 0");
        var clips = animator.GetCurrentAnimatorClipInfo(-1);
        Expect.That(clips.Length == 1 && clips[0].weight == 1f, "GetCurrentAnimatorClipInfo at layer -1 selects layer 0");
        var listed = new List<AnimatorClipInfo>();
        animator.GetCurrentAnimatorClipInfo(-1, listed);
        Expect.That(listed.Count == 1, "the list overload at layer -1 selects layer 0");
    }

    private static void CurrentStateReportsTheParentPathHash()
    {
        var (animator, _) = Walker();
        animator.Play("Walk");
        var state = animator.GetCurrentAnimatorStateInfo(0);
        Expect.Equal(Animator.StringToHash("Base Layer"), state.nameHash, "nameHash is the parent path hash");
        Expect.That(state.IsName("Base Layer"), "IsName accepts the parent path");
    }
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
        Expect.Equal(0, animator.layerCount, "a name-only imported controller stays at 0");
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
        var animator = new Animator { runtimeAnimatorController = new PlannedAnimatorController([], definitions, new PlannedAnimatorState[0], 0) };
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
            ], new PlannedAnimatorState[0], 0),
        };
        Expect.Equal(11, animator.GetInteger("Speed"), "duplicate names select the first matching slot");
        Expect.Equal(11, animator.GetInteger(7), "duplicate hashes select the first matching slot");
        Expect.Equal(0.5f, animator.GetFloat("Speed"), "name lookup skips earlier slots of the wrong type");
        Expect.Equal(0.75f, animator.GetFloat(7), "hash lookup skips earlier slots of the wrong type");
    }
}
