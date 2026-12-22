using Disunity.Hosting;
using UnityEngine;

/// <summary>Registration and override behaviour of script-built controllers: clips and
/// controllers register with the world, changes re-register on reassignment, and state
/// names follow the base controller through nested overrides.</summary>
internal static class AnimatorRegistrationTests
{
    [ManagedTest("AnimatorRegistrationTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 283)]
    public static void Run()
    {
        var failures = new List<Exception>();
        foreach (Action test in new Action[]
        {
            ClipHandlesAreReissuedOnAFreshWorld,
            ChangedClipsReregisterAndOldSnapshotsStillReport,
            SameControllerAssignmentReregistersWithoutResettingParameters,
            OverrideControllersReregisterOnChanges,
            OverrideStatesKeepBaseNames,
            NestedOverrideStatesKeepBaseNames,
            UnsupportedCurvesAreReportedAsDiagnostics,
            OverrideControllerHoldsData,
            SwappingOverrideAndBaseControllersReregisters,
            NestedOverridesChainThroughTwoLevels,
            TwoAnimatorsSharingAControllerReregisterTogether,
            SameControllerReassignmentPlaysEditedCurve,
            ClipInfoReportsOldSnapshotWhilePlaying,
            ClipInfoKeepsReplacedOverride,
            OverrideControllersReregisterOnDistinctValueChange,
            RenamingOriginalClipRenamesOverrideState,
            SameControllerWithoutPlaybackStopsPlayback,
            NestedOverrideIndexerUsesBaseStateNames,
            AssignmentThatClosesAnOverrideCycleIsRefused,
            LayerCountFollowsThePlayingSnapshotNotTheCurrentBase,
            ClipSwapWithCollidingRegistrationRevisionReregisters,
            OverrideIndexerMatchesExplicitStateNamesNotClipNames,
        })
        {
            try { test(); }
            catch (Exception error) { failures.Add(new InvalidOperationException(test.Method.Name, error)); }
        }
        if (failures.Count != 0) throw new AggregateException(failures);
        Console.WriteLine("PASS: clip and controller registrations follow edits, overrides and fresh worlds");
    }

    private static void ClipHandlesAreReissuedOnAFreshWorld()
    {
        var clip = new AnimationClip { name = "Walk", legacy = true };
        clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
        var controller = new TwoClips(clip, new AnimationClip { name = "Idle" });
        for (var round = 0; round < 2; round++)
        {
            DisunityHost.LoadWorld();
            try
            {
                // Occupy the first id in the second world so a stale handle would name a different clip.
                if (round == 1) Expect.Equal(1UL, AnimatorWorld.RegisterClip(new AnimationClip()), "ids restart at one");
                var root = DisunityHost.CreateGameObject();
                var child = DisunityHost.CreateGameObject();
                child.transform.SetParent(root.transform, false);
                child.name = "Child";
                var animator = root.AddComponent<Animator>();
                animator.runtimeAnimatorController = controller;
                Expect.Equal((ulong)round + 1, AnimatorWorld.ClipHandleOf(clip), "clip registered in this world");
                animator.Play("Walk");
                DisunityHost.Step(0f);
                DisunityHost.Step(0.25f);
                DisunityHost.Step(0.25f);
                Expect.Near(0.5f, child.transform.localPosition.x, "the same controller plays in both worlds");
            }
            finally { DisunityHost.UnloadWorld(); }
            Expect.Equal(0UL, AnimatorWorld.ClipHandleOf(clip), "unload retires clip handles immediately");
        }
    }
    private static void ChangedClipsReregisterAndOldSnapshotsStillReport()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var child = DisunityHost.CreateGameObject();
            child.transform.SetParent(root.transform, false);
            child.name = "Child";
            var clip = new AnimationClip { name = "Walk", legacy = true };
            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var animator = root.AddComponent<Animator>();
            var controller = new TwoClips(clip, new AnimationClip { name = "Idle" });
            animator.runtimeAnimatorController = controller;
            var first = AnimatorWorld.ClipHandleOf(clip);
            Expect.That(first != 0, "the clip registered once");
            animator.Play("Walk");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 3f);
            DisunityHost.Step(1f / 6f);
            Expect.Near(0.5f, child.transform.localPosition.x, "the first snapshot plays");

            // A second registration of an unchanged clip reuses the handle.
            Expect.Equal(first, AnimatorWorld.RegisterClip(clip), "an unchanged clip keeps its handle");

            // Editing the curve and re-registering gives the world the new values.
            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            var second = AnimatorWorld.RegisterClip(clip);
            Expect.That(second != first, "an edited clip gets a new handle");
            animator.runtimeAnimatorController = controller;
            animator.Play("Walk");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 3f);
            DisunityHost.Step(1f / 6f);
            Expect.Near(1f, child.transform.localPosition.x, "the edited curve reaches the world");

            // The clip reports through the current registration while playing.
            var info = animator.GetCurrentAnimatorClipInfo(0);
            Expect.That(info.Length == 1 && info[0].clip == clip, "clip info finds the playing clip after re-registration");

            // ClearCurves and a rename each take a new handle on the next registration.
            clip.ClearCurves();
            var cleared = AnimatorWorld.RegisterClip(clip);
            Expect.That(cleared != second, "ClearCurves takes a new handle");
            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            clip.name = "WalkTwo";
            var renamed = AnimatorWorld.RegisterClip(clip);
            Expect.That(renamed != cleared, "a rename takes a new handle");
            Expect.That(renamed != 0, "the renamed clip registers");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void SameControllerAssignmentReregistersWithoutResettingParameters()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var child = DisunityHost.CreateGameObject();
            child.transform.SetParent(root.transform, false);
            child.name = "Child";
            var clip = new AnimationClip { name = "Walk", legacy = true };
            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var definitions = new AnimatorControllerParameter[]
            {
                new("Speed", Animator.StringToHash("Speed"), AnimatorControllerParameterType.Float) { defaultFloat = 0.25f },
            };
            var animator = root.AddComponent<Animator>();
            var controller = new ParameteredController([clip], definitions);
            animator.runtimeAnimatorController = controller;
            animator.SetFloat("Speed", 3f);
            Expect.Near(3f, animator.GetFloat("Speed"), "the parameter takes its live value");

            // Assigning the same reference again must keep the live parameter values.
            animator.runtimeAnimatorController = controller;
            Expect.Near(3f, animator.GetFloat("Speed"), "reassigning the same controller keeps parameter values");
            Expect.That(AnimatorWorld.ClipHandleOf(clip) != 0, "the controller still registers its clip");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void OverrideControllersReregisterOnChanges()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var child = DisunityHost.CreateGameObject();
            child.transform.SetParent(root.transform, false);
            child.name = "Child";
            var original = new AnimationClip { name = "Walk", legacy = true };
            original.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var replacement = new AnimationClip { name = "FastWalk", legacy = true };
            replacement.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 4f));
            var other = new AnimationClip { name = "Idle" };
            var animator = root.AddComponent<Animator>();
            var overrides = new AnimatorOverrideController(new TwoClips(original, other));
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            // Changing the base controller also re-registers, with a distinct
            // value: a quarter second of the 8x clip reads 2. Covered more
            // fully by OverrideControllersReregisterOnDistinctValueChange.
            var fast = new AnimationClip { name = "Fast", legacy = true };
            fast.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 8f));
            overrides.runtimeAnimatorController = new TwoClips(fast, other);
            animator.runtimeAnimatorController = overrides;
            animator.Play("Fast");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 6f);
            DisunityHost.Step(1f / 12f);
            Expect.Near(2f, child.transform.localPosition.x, "a base change reaches the world on reassignment");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void OverrideStatesKeepBaseNames()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var child = DisunityHost.CreateGameObject();
            child.transform.SetParent(root.transform, false);
            child.name = "Child";
            var original = new AnimationClip { name = "Walk", legacy = true };
            original.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var replacement = new AnimationClip { name = "Replacement", legacy = true };
            replacement.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            var idle = new AnimationClip { name = "Idle" };
            var overrides = new AnimatorOverrideController(new TwoClips(original, idle));
            overrides["Walk"] = replacement;
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = overrides;
            var warnings = AnimationTests.Warnings(() => animator.Play("Walk"));
            Expect.That(warnings.Count == 0, $"Play by the base name should not warn: {string.Join("|", warnings)}");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 3f);
            DisunityHost.Step(1f / 6f);
            Expect.Near(1f, child.transform.localPosition.x, "the override clip plays under the base name");
            var state = animator.GetCurrentAnimatorStateInfo(0);
            Expect.That(state.IsName("Walk"), "state info reports the base name");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void NestedOverrideStatesKeepBaseNames()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var child = DisunityHost.CreateGameObject();
            child.transform.SetParent(root.transform, false);
            child.name = "Child";
            var original = new AnimationClip { name = "Walk", legacy = true };
            original.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var middle = new AnimationClip { name = "Middle", legacy = true };
            middle.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 3f));
            var final = new AnimationClip { name = "Final", legacy = true };
            final.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 4f));
            var idle = new AnimationClip { name = "Idle" };
            var inner = new AnimatorOverrideController(new TwoClips(original, idle));
            inner["Walk"] = middle;
            var outer = new AnimatorOverrideController(inner);
            outer["Walk"] = final;
            Expect.That(outer["Walk"] == final && outer.animationClips[0] == final, "the outer override resolves through the inner override");
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = outer;
            var warnings = AnimationTests.Warnings(() => animator.Play("Walk"));
            Expect.That(warnings.Count == 0, $"Play by the base name should not warn: {string.Join("|", warnings)}");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 3f);
            DisunityHost.Step(1f / 6f);
            Expect.Near(2f, child.transform.localPosition.x, "the outer override plays under the base name");
            Expect.That(animator.GetCurrentAnimatorStateInfo(0).IsName("Walk"), "state info reports the base name");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void UnsupportedCurvesAreReportedAsDiagnostics()
    {
        DisunityHost.LoadWorld();
        try
        {
            var root = DisunityHost.CreateGameObject();
            var clip = new AnimationClip { name = "Mixed", legacy = true };
            clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            clip.SetCurve("", typeof(Renderer), "m_Materials", AnimationCurve.Linear(0f, 0f, 1f, 1f));
            var animator = root.AddComponent<Animator>();
            animator.runtimeAnimatorController = new TwoClips(clip, new AnimationClip { name = "Idle" });
            animator.Play("Mixed");
            DisunityHost.Step(0f);
            var count = AnimatorWorld.DiagnosticCount(animator);
            Expect.That(count >= 1, $"unsupported curves are counted in diagnostics: {count}");
        }
        finally { DisunityHost.UnloadWorld(); }
    }
    private static void OverrideControllerHoldsData()
    {
        var idle = new AnimationClip { name = "Idle" };
        var walk = new AnimationClip { name = "Walk" };
        var fast = new AnimationClip { name = "FastWalk" };
        var empty = new AnimatorOverrideController();
        Expect.That(empty.runtimeAnimatorController == null && empty.overridesCount == 0 && empty.animationClips.Length == 0, "an override controller without a base has no clips");
        var overrides = new AnimatorOverrideController(new TwoClips(idle, walk));
        Expect.That(overrides.overridesCount == 2, "one override slot per base clip");
        Expect.That(overrides["Walk"] == walk && overrides[idle] == idle, "an unoverridden clip reads as itself");
        overrides["Walk"] = fast;
        Expect.That(overrides["Walk"] == fast && overrides[walk] == fast, "an override is found by name and by original clip");
        Expect.That(overrides.animationClips.SequenceEqual([idle, fast]), "animationClips lists the effective clips");
        var pairs = new List<KeyValuePair<AnimationClip, AnimationClip>>();
        overrides.GetOverrides(pairs);
        Expect.That(pairs.Count == 2 && pairs[0].Key == idle && pairs[0].Value == null && pairs[1].Key == walk && pairs[1].Value == fast, "GetOverrides pairs originals with overrides or null");
        overrides.ApplyOverrides([new(idle, fast), new(walk, null!)]);
        Expect.That(overrides[idle] == fast && overrides[walk] == walk, "ApplyOverrides sets and clears overrides");
        Expect.That(AnimationTests.Warnings(() => overrides["Missing"] = fast).Count == 1 && overrides["Missing"] == null, "an unknown clip name warns and reads null");
        Expect.Throws<ArgumentNullException>(() => overrides.GetOverrides(null!), "null list");
        overrides.runtimeAnimatorController = null;
        Expect.That(overrides.overridesCount == 0, "dropping the base controller drops the slots");
    }

    private static AnimationClip LinearClip(string name, float end)
    {
        var clip = new AnimationClip { name = name, legacy = true };
        clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, end));
        return clip;
    }

    private static (GameObject root, GameObject child, Animator animator) AnimatorWithChild()
    {
        var root = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(root.transform, false);
        child.name = "Child";
        return (root, child, root.AddComponent<Animator>());
    }

    private static void HalfSecond(Animator animator, GameObject child, float expected)
    {
        DisunityHost.Step(0f);
        DisunityHost.Step(1f / 3f);
        DisunityHost.Step(1f / 6f);
        Expect.Near(expected, child.transform.localPosition.x, $"half-second sample is {expected}");
    }

    private static void SwappingOverrideAndBaseControllersReregisters()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            // One override object, two clips of the same shape, swapped inside
            // the same controller object and re-assigned by the same reference.
            var walkOne = LinearClip("Walk", 1f);
            var walkTwo = LinearClip("Walk", 2f);
            var baseController = new TwoClips(walkOne, new AnimationClip { name = "Idle" });
            var overrides = new AnimatorOverrideController(baseController);
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            var baseSecond = new TwoClips(walkTwo, new AnimationClip { name = "Idle" });
            overrides.runtimeAnimatorController = baseSecond;
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);

            overrides.runtimeAnimatorController = baseController;
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            // The same swap inside one plain controller object. Both clips have the
            // same name and revision count, so only their identity differs.
            AnimationClip[] held = [walkOne, new AnimationClip { name = "Idle" }];
            var plain = new HeldClips(held);
            animator.runtimeAnimatorController = plain;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);
            held[0] = walkTwo;
            animator.runtimeAnimatorController = plain;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void NestedOverridesChainThroughTwoLevels()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var baseClip = LinearClip("A", 1f);
            var middle = LinearClip("B", 3f);
            var final = LinearClip("C", 5f);
            var inner = new AnimatorOverrideController(new TwoClips(baseClip, new AnimationClip { name = "Idle" }));
            inner["A"] = middle;
            var outer = new AnimatorOverrideController(inner);
            outer["A"] = final;
            animator.runtimeAnimatorController = outer;
            animator.Play("A");
            HalfSecond(animator, child, 2.5f);
            Expect.That(animator.GetCurrentAnimatorStateInfo(0).IsName("A"), "the state keeps the base name A");

            var innerReplacement = LinearClip("B", 7f);
            inner["A"] = innerReplacement;
            animator.runtimeAnimatorController = outer;
            animator.Play("A");
            HalfSecond(animator, child, 3.5f);
            Expect.That(outer["A"] == innerReplacement, "the outer lookup follows the inner replacement, not the old final");

            outer["A"] = null!;
            animator.runtimeAnimatorController = outer;
            animator.Play("A");
            HalfSecond(animator, child, 3.5f);

            var duplicateOne = LinearClip("Dup", 1f);
            var duplicateTwo = LinearClip("Dup", 3f);
            var duplicates = new TwoClips(duplicateOne, duplicateTwo);
            Expect.Equal(2, duplicates.animationClips.Length, "two clips sharing a name stay distinct");
            animator.runtimeAnimatorController = duplicates;
            animator.Play("Dup");
            HalfSecond(animator, child, 0.5f);

            // Override one of the two by clip and re-assign; the other still plays.
            var duplicateReplacement = LinearClip("DupReplacement", 4f);
            var duplicateOverrides = new AnimatorOverrideController(duplicates);
            duplicateOverrides[duplicateOne] = duplicateReplacement;
            animator.runtimeAnimatorController = duplicateOverrides;
            animator.Play("Dup");
            HalfSecond(animator, child, 2f);
            Expect.That(duplicateOverrides[duplicateOne] == duplicateReplacement, "the by-clip override sticks");
            Expect.That(duplicateOverrides.animationClips.Contains(duplicateTwo), "the other same-named clip still lists");
            Expect.That(AnimatorWorld.ClipHandleOf(duplicateTwo) != 0, "the other clip still registers its own curve");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void TwoAnimatorsSharingAControllerReregisterTogether()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child1, animator1) = AnimatorWithChild();
            var (_, child2, animator2) = AnimatorWithChild();
            var clip = LinearClip("Walk", 1f);
            var controller = new TwoClips(clip, new AnimationClip { name = "Idle" });
            animator1.runtimeAnimatorController = controller;
            animator2.runtimeAnimatorController = controller;
            animator1.Play("Walk");
            animator2.Play("Walk");
            HalfSecond(animator1, child1, 0.5f);
            Expect.Near(0.5f, child2.transform.localPosition.x, "the second animator plays the first curve");

            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 3f));
            animator1.runtimeAnimatorController = controller;
            animator2.runtimeAnimatorController = controller;
            animator1.Play("Walk");
            animator2.Play("Walk");
            HalfSecond(animator1, child1, 1.5f);
            Expect.Near(1.5f, child2.transform.localPosition.x, "both animators play the edited curve");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void SameControllerReassignmentPlaysEditedCurve()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var clip = LinearClip("Walk", 1f);
            var definitions = new AnimatorControllerParameter[]
            {
                new("Speed", Animator.StringToHash("Speed"), AnimatorControllerParameterType.Float) { defaultFloat = 0.25f },
            };
            var controller = new ParameteredController([clip], definitions);
            animator.runtimeAnimatorController = controller;
            animator.SetFloat("Speed", 3f);
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 4f));
            animator.runtimeAnimatorController = controller;
            Expect.Near(3f, animator.GetFloat("Speed"), "reassignment keeps the parameter value");
            animator.Play("Walk");
            HalfSecond(animator, child, 2f);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void ClipInfoReportsOldSnapshotWhilePlaying()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var clip = LinearClip("Walk", 1f);
            var controller = new TwoClips(clip, new AnimationClip { name = "Idle" });
            animator.runtimeAnimatorController = controller;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            clip.SetCurve("Child", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 1f, 2f));
            var second = AnimatorWorld.RegisterClip(clip);
            Expect.That(second != 0, "the edited clip registers a new handle");
            var info = animator.GetCurrentAnimatorClipInfo(0);
            Expect.That(info.Length == 1 && info[0].clip == clip,
                "clip info still reports the playing clip from its old snapshot");
            animator.runtimeAnimatorController = controller;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);
            var after = animator.GetCurrentAnimatorClipInfo(0);
            Expect.That(after.Length == 1 && after[0].clip == clip, "clip info reports the clip after reassignment");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void ClipInfoKeepsReplacedOverride()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var original = LinearClip("Walk", 1f);
            var replacement = LinearClip("FastWalk", 2f);
            var overrides = new AnimatorOverrideController(new TwoClips(original, new AnimationClip { name = "Idle" }));
            overrides["Walk"] = replacement;
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);

            var newer = LinearClip("Newer", 4f);
            overrides["Walk"] = newer;
            var info = animator.GetCurrentAnimatorClipInfo(0);
            Expect.That(info.Length == 1 && info[0].clip == replacement,
                "clip info keeps the clip that was playing when the override changed");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void OverrideControllersReregisterOnDistinctValueChange()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var original = LinearClip("Walk", 1f);
            var replacement = LinearClip("FastWalk", 4f);
            var overrides = new AnimatorOverrideController(new TwoClips(original, new AnimationClip { name = "Idle" }));
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            overrides["Walk"] = replacement;
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 2f);

            var fast = LinearClip("Fast", 8f);
            overrides.runtimeAnimatorController = new TwoClips(fast, new AnimationClip { name = "Idle" });
            animator.runtimeAnimatorController = overrides;
            animator.Play("Fast");
            DisunityHost.Step(0f);
            DisunityHost.Step(1f / 3f);
            DisunityHost.Step(1f / 6f);
            Expect.Near(4f, child.transform.localPosition.x, "the base change plays the new clip at a distinct value");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void RenamingOriginalClipRenamesOverrideState()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var original = LinearClip("Walk", 1f);
            var replacement = LinearClip("Replacement", 2f);
            var baseController = new TwoClips(original, new AnimationClip { name = "Idle" });
            var overrides = new AnimatorOverrideController(baseController);
            overrides["Walk"] = replacement;
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);

            original.name = "Stroll";
            animator.runtimeAnimatorController = overrides;
            var warnings = AnimationTests.Warnings(() => animator.Play("Stroll"));
            Expect.That(warnings.Count == 0, $"Play by the renamed state should not warn: {string.Join("|", warnings)}");
            HalfSecond(animator, child, 1f);
            Expect.That(animator.GetCurrentAnimatorStateInfo(0).IsName("Stroll"), "state info reports the renamed state");
            Expect.That(overrides["Stroll"] == replacement, "the override resolves by the renamed clip name");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void SameControllerWithoutPlaybackStopsPlayback()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var clip = LinearClip("Walk", 1f);
            var overrides = new AnimatorOverrideController(new TwoClips(clip, new AnimationClip { name = "Idle" }));
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            overrides.runtimeAnimatorController = null;
            animator.runtimeAnimatorController = overrides;
            Expect.Equal(0, animator.GetCurrentAnimatorClipInfoCount(0), "an override without a base stops playback");
            var stoppedAt = child.transform.localPosition.x;
            DisunityHost.Step(0.25f);
            Expect.Near(stoppedAt, child.transform.localPosition.x, "the child's position no longer changes after the base is lost");

            var other = new TwoClips(LinearClip("Walk", 1f), new AnimationClip { name = "Idle" });
            animator.runtimeAnimatorController = other;
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);
            var planned = new PlannedControllerOnly();
            animator.runtimeAnimatorController = planned;
            Expect.Equal(0, animator.GetCurrentAnimatorClipInfoCount(0), "a name-only controller stops playback");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void NestedOverrideIndexerUsesBaseStateNames()
    {
        var original = new AnimationClip { name = "Walk" };
        var middle = new AnimationClip { name = "Middle" };
        var final = new AnimationClip { name = "Final" };
        var idle = new AnimationClip { name = "Idle" };
        var inner = new AnimatorOverrideController(new TwoClips(original, idle));
        inner["Walk"] = middle;
        var outer = new AnimatorOverrideController(inner);
        outer["Walk"] = final;
        Expect.That(outer["Walk"] == final, "the indexer resolves the base state name through both levels");
        Expect.That(outer["Middle"] is null, "the indexer does not resolve the inner replacement name");
        Expect.That(outer["Final"] is null, "the indexer does not resolve the outer replacement name");
        var pairs = new List<KeyValuePair<AnimationClip, AnimationClip>>();
        outer.GetOverrides(pairs);
        Expect.That(pairs.Count == 2 && pairs[0].Key == middle && pairs[0].Value == final,
            "GetOverrides keys on the listed clip and pairs the outer replacement");
        Expect.That(outer.animationClips.SequenceEqual([final, idle]), "animationClips lists the effective clips");
    }

    private static void AssignmentThatClosesAnOverrideCycleIsRefused()
    {
        var walk = new AnimationClip { name = "Walk" };
        var idle = new AnimationClip { name = "Idle" };
        var a = new AnimatorOverrideController(new TwoClips(walk, idle));
        var b = new AnimatorOverrideController(new TwoClips(walk, idle));
        var bBase = b.runtimeAnimatorController;
        a.runtimeAnimatorController = b;
        var warnings = AnimationTests.Warnings(() => b.runtimeAnimatorController = a);
        Expect.That(ReferenceEquals(b.runtimeAnimatorController, bBase), "closing a two-controller cycle keeps the existing base");
        Expect.That(warnings.Count == 1, $"closing a cycle warns once: {string.Join("|", warnings)}");
        Expect.That(a.animationClips.Length == 2, "the chain still reads after the refused assignment");

        var self = new AnimatorOverrideController(new TwoClips(walk, idle));
        warnings = AnimationTests.Warnings(() => self.runtimeAnimatorController = self);
        Expect.That(!ReferenceEquals(self.runtimeAnimatorController, self), "an override cannot become its own base");
        Expect.That(warnings.Count == 1, $"a self assignment warns once: {string.Join("|", warnings)}");
        Expect.That(self.animationClips.Length == 2, "the refused self assignment leaves the old base");
    }

    private static void LayerCountFollowsThePlayingSnapshotNotTheCurrentBase()
    {
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            var clip = LinearClip("Walk", 1f);
            var overrides = new AnimatorOverrideController(new TwoClips(clip, new AnimationClip { name = "Idle" }));
            animator.runtimeAnimatorController = overrides;
            animator.Play("Walk");
            DisunityHost.Step(0f);
            Expect.Equal(1, animator.layerCount, "a playing override reports one layer");

            // Losing the base after playback started must not drop the layer
            // while the snapshot still plays, but must once the animator is reassigned.
            overrides.runtimeAnimatorController = null;
            Expect.Equal(1, animator.layerCount, "layerCount follows the playing snapshot, not the current base");
            animator.runtimeAnimatorController = overrides;
            Expect.Equal(0, animator.layerCount, "reassignment to a baseless override drops the layer");
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void ClipSwapWithCollidingRegistrationRevisionReregisters()
    {
        // A colliding pair for the multiplied-hash revision: two clips whose
        // (id, name, revision) folds land on the same long, with a different
        // curve value. Register the controller, swap the clip, reassign, and
        // the world must play the swapped clip.
        DisunityHost.LoadWorld();
        try
        {
            var (_, child, animator) = AnimatorWithChild();
            AnimationClip[] held = [LinearClip("Walk", 1f), new AnimationClip { name = "Idle" }];
            var controller = new HeldClips(held);
            animator.runtimeAnimatorController = controller;
            var registered = AnimatorWorld.RegisteredFingerprint(controller);
            animator.Play("Walk");
            HalfSecond(animator, child, 0.5f);

            held[0] = LinearClip("Walk", 2f);
            // Only the clip identity differs. The change must still report,
            // even when the two clips would fold to the same hash revision.
            Expect.That(controller.RegistrationChanged(registered),
                "a clip swap reports a change against the registered fingerprint");
            animator.runtimeAnimatorController = controller;
            animator.Play("Walk");
            HalfSecond(animator, child, 1f);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void OverrideIndexerMatchesExplicitStateNamesNotClipNames()
    {
        var stride = new AnimationClip { name = "Stride" };
        var idle = new AnimationClip { name = "Idle" };
        var baseController = new PlannedAnimatorController([stride, idle], [],
            [
                new(stride, Animator.StringToHash("Walk"), Animator.StringToHash("Base Layer.Walk"), 1f, "Walk"),
                new(idle, Animator.StringToHash("Idle"), Animator.StringToHash("Base Layer.Idle"), 1f, "Idle"),
            ], defaultState: 0);
        var overrides = new AnimatorOverrideController(baseController);
        var replacement = new AnimationClip { name = "Replacement" };
        Expect.That(overrides["Walk"] == stride, "the indexer reads by the explicit state name");
        Expect.That(overrides["Stride"] is null, "the indexer does not read by the clip name");
        var warnings = AnimationTests.Warnings(() => overrides["Stride"] = replacement);
        Expect.That(warnings.Count == 1, $"writing by the clip name warns: {string.Join("|", warnings)}");
        overrides["Walk"] = replacement;
        Expect.That(overrides["Walk"] == replacement, "the indexer writes by the explicit state name");
    }

    private sealed class PlannedControllerOnly : RuntimeAnimatorController
    {
        internal override bool HasPlaybackData => false;
    }

    private sealed class HeldClips(AnimationClip[] clips) : RuntimeAnimatorController
    {
        public override AnimationClip[] animationClips => clips;
    }

    private sealed class TwoClips(AnimationClip a, AnimationClip b) : RuntimeAnimatorController
    {
        public override AnimationClip[] animationClips => [a, b];
    }

    private sealed class ParameteredController(AnimationClip[] clips, AnimatorControllerParameter[] definitions) : RuntimeAnimatorController
    {
        public override AnimationClip[] animationClips => (AnimationClip[])clips.Clone();
        internal override ParameterTable Parameters { get; } = new(definitions);
    }

}
