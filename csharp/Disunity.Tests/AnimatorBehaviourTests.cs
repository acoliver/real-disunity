using Disunity.Hosting;
using UnityEngine;

internal static class AnimatorBehaviourTests
{
    [ManagedTest("AnimatorBehaviourTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 84)]
    public static void Run()
    {
        InOwnWorld(MessagesAndQueries);
        InOwnWorld(CopiesArePerAnimatorAndClone);
        InOwnWorld(ControllerChangesDropCopies);
        InOwnWorld(AnimatorCallbacksRunBeforeLateUpdate);
        InOwnWorld(EnterControllerReplacementStopsOldBehaviours);
        InOwnWorld(ExitControllerReplacementStopsNewStateEnter);
        InOwnWorld(DestroyDuringEnterStopsLaterFrames);
        InOwnWorld(OverrideKeepsBehaviours);
        InOwnWorld(CallbackExceptionsAreReported);
        InOwnWorld(DisabledAndInactiveAreSilent);
    }

    // Animators left by one case would add their messages to the next case's events.
    private static void InOwnWorld(Action test)
    {
        DisunityHost.LoadWorld();
        try { test(); }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static void AnimatorCallbacksRunBeforeLateUpdate()
    {
        Events.Clear();
        var animator = MakeAnimator(ScriptableObject.CreateInstance<Recorder>(), null);
        animator.gameObject.AddComponent<LateRecorder>();
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "enter:Idle", "late" }, Events, "state enter precedes script LateUpdate");
    }

    private static void EnterControllerReplacementStopsOldBehaviours()
    {
        Events.Clear();
        var replacement = Controller(ScriptableObject.CreateInstance<Recorder>(), null);
        var switcher = ScriptableObject.CreateInstance<ControllerSwitcher>();
        switcher.Replacement = replacement;
        Attach(ControllerWithBehaviours(switcher, ScriptableObject.CreateInstance<Recorder>()));
        DisunityHost.Step(0.1f);
        Expect.Sequence(Array.Empty<string>(), Events, "replacing controller stops old state callbacks");
        Events.Clear();
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "enter:Idle" }, Events, "replacement controller enters on next evaluation");
    }

    private static void ExitControllerReplacementStopsNewStateEnter()
    {
        Events.Clear();
        var replacement = Controller(ScriptableObject.CreateInstance<Recorder>(), null);
        var switcher = ScriptableObject.CreateInstance<ControllerSwitcher>();
        switcher.ReplaceOnExit = true;
        switcher.Replacement = replacement;
        var animator = Attach(ControllerWithExitSwitcher(switcher));
        DisunityHost.Step(0.1f);
        Events.Clear();
        animator.Play("Walk");
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "exit:Idle" }, Events, "controller replacement during exit suppresses old state enter");
    }

    private static void DestroyDuringEnterStopsLaterFrames()
    {
        Events.Clear();
        var destroyer = ScriptableObject.CreateInstance<Destroyer>();
        var animator = Attach(ControllerWithBehaviours(destroyer, ScriptableObject.CreateInstance<Recorder>()));
        var copy = animator.GetBehaviour<Destroyer>()!;
        var before = DisunityHost.ScriptExceptionCount;
        DisunityHost.Step(0.1f);
        Expect.Equal(1, copy.Calls, "destroy callback ran once");
        Expect.Equal(before, DisunityHost.ScriptExceptionCount, "destroying animator during enter does not throw");
        Expect.Sequence(new[] { "enter:Idle" }, Events, "a destroyed animator stays usable until the frame ends");
        Events.Clear();
        DisunityHost.Step(0.1f);
        Expect.Equal(1, copy.Calls, "a destroyed animator gets no later enter");
        Expect.Equal(0, Events.Count, "a destroyed animator gets no later callbacks");
    }

    private static void MessagesAndQueries()
    {
        Events.Clear();
        var enterIdle = ScriptableObject.CreateInstance<Recorder>();
        var enterWalk = ScriptableObject.CreateInstance<Recorder>();
        var animator = MakeAnimator(enterIdle, enterWalk);
        Expect.That(animator.GetBehaviour<Recorder>() != enterIdle, "GetBehaviour returns animator-owned copy");
        Expect.Equal(2, animator.GetBehaviours<Recorder>().Length, "all behaviours follow state order");
        Expect.Equal(1, animator.GetBehaviours(Animator.StringToHash("Base Layer.Idle"), 0).Length, "state and layer lookup");
        Expect.Equal(0, animator.GetBehaviours(Animator.StringToHash("Base Layer.Idle"), 1).Length, "other layers are empty");
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "enter:Idle" }, Events, "default enters on first evaluation");
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "enter:Idle", "update:Idle" }, Events, "same state updates on later frames");
        animator.Play("Walk");
        DisunityHost.Step(0.1f);
        Expect.Sequence(new[] { "enter:Idle", "update:Idle", "exit:Idle", "enter:Walk" }, Events, "state change exits then enters");
        Expect.Equal("Walk", animator.GetBehaviours<Recorder>()[1].LastClip, "enter sees current state's clip");
    }

    private static void CopiesArePerAnimatorAndClone()
    {
        var authored = ScriptableObject.CreateInstance<Recorder>();
        var controller = Controller(authored, null);
        var first = Attach(controller);
        var second = Attach(controller);
        var a = first.GetBehaviour<Recorder>()!;
        var b = second.GetBehaviour<Recorder>()!;
        Expect.That(!ReferenceEquals(a, b) && !ReferenceEquals(a, authored), "animators own separate copies");
        a.Count = 9;
        Expect.Equal(0, b.Count, "behaviour fields are isolated");
        var clone = UnityEngine.Object.Instantiate(first.gameObject).GetComponent<Animator>()!;
        Expect.That(!ReferenceEquals(a, clone.GetBehaviour<Recorder>()), "clone receives its own behaviour copy");
    }

    private static void ControllerChangesDropCopies()
    {
        var first = ScriptableObject.CreateInstance<Recorder>();
        var second = ScriptableObject.CreateInstance<Recorder>();
        var animator = MakeAnimator(first, null);
        var oldCopy = animator.GetBehaviour<Recorder>();
        animator.runtimeAnimatorController = Controller(second, null);
        Expect.That(!ReferenceEquals(oldCopy, animator.GetBehaviour<Recorder>()), "controller change replaces owned copies");
        animator.runtimeAnimatorController = null;
        Expect.That(animator.GetBehaviour<Recorder>() is null, "clearing controller drops behaviour copies");
        Expect.Equal(0, animator.GetBehaviours<Recorder>().Length, "cleared controller has no behaviours");
    }

    private static void OverrideKeepsBehaviours()
    {
        var authored = ScriptableObject.CreateInstance<Recorder>();
        var basis = Controller(authored, null);
        var replacement = new AnimatorOverrideController(basis);
        var animator = Attach(replacement);
        var found = animator.GetBehaviour<Recorder>();
        Expect.That(found is not null && !ReferenceEquals(found, authored), "override retains a copied base behaviour");
        Expect.Equal(1, animator.GetBehaviours(Animator.StringToHash("Base Layer.Idle"), 0).Length,
            "override state lookup retains base behaviours");
    }

    private static void CallbackExceptionsAreReported()
    {
        Events.Clear();
        var throwing = ScriptableObject.CreateInstance<Thrower>();
        var recorder = ScriptableObject.CreateInstance<Recorder>();
        Attach(ControllerWithBehaviours(throwing, recorder));
        var before = DisunityHost.ScriptExceptionCount;
        DisunityHost.Step(0.1f);
        Expect.Equal(before + 1, DisunityHost.ScriptExceptionCount, "callback exception is reported");
        Expect.Sequence(new[] { "enter:Idle" }, Events, "callbacks after an exception still run");
    }

    private static PlannedAnimatorController ControllerWithBehaviours(StateMachineBehaviour first, StateMachineBehaviour? second)
    {
        var behaviours = second is null ? new[] { first } : new[] { first, second };
        return new PlannedAnimatorController([], [],
        [new(null, Animator.StringToHash("Idle"), Animator.StringToHash("Base Layer.Idle"), 1f, "Idle", behaviours)], 0);
    }

    private static PlannedAnimatorController ControllerWithExitSwitcher(ControllerSwitcher switcher)
    {
        var clip = new AnimationClip { name = "Walk" };
        return new PlannedAnimatorController([clip], [],
        [
            new(null, Animator.StringToHash("Idle"), Animator.StringToHash("Base Layer.Idle"), 1f, "Idle", [switcher]),
            new(clip, Animator.StringToHash("Walk"), Animator.StringToHash("Base Layer.Walk"), 1f, "Walk",
                [ScriptableObject.CreateInstance<Recorder>()]),
        ], 0);
    }

    private sealed class LateRecorder : MonoBehaviour
    {
        private void LateUpdate() => Events.Add("late");
    }

    private sealed class ControllerSwitcher : StateMachineBehaviour
    {
        public RuntimeAnimatorController? Replacement;
        public bool ReplaceOnExit;

        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            if (!ReplaceOnExit) animator.runtimeAnimatorController = Replacement;
        }

        public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Events.Add("exit:Idle");
            if (ReplaceOnExit) animator.runtimeAnimatorController = Replacement;
        }
    }

    private sealed class Destroyer : StateMachineBehaviour
    {
        public int Calls;
        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Calls++;
            UnityEngine.Object.Destroy(animator.gameObject);
        }
    }


    private sealed class Thrower : StateMachineBehaviour
    {
        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) =>
            throw new InvalidOperationException("test callback failure");
    }

    private static void DisabledAndInactiveAreSilent()
    {
        Events.Clear();
        var disabled = MakeAnimator(ScriptableObject.CreateInstance<Recorder>(), null);
        disabled.enabled = false;
        var inactive = MakeAnimator(ScriptableObject.CreateInstance<Recorder>(), null);
        inactive.gameObject.SetActive(false);
        DisunityHost.Step(0.1f);
        Expect.Equal(0, Events.Count, "disabled and inactive animators receive no callbacks");
    }

    private static Animator MakeAnimator(Recorder? idle, Recorder? walk) => Attach(Controller(idle, walk));

    private static PlannedAnimatorController Controller(Recorder? idle, Recorder? walk)
    {
        var clip = new AnimationClip { name = "Walk" };
        clip.SetCurve("", typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, 0f, 2f, 2f));
        return new PlannedAnimatorController([clip], [],
        [
            new(null, Animator.StringToHash("Idle"), Animator.StringToHash("Base Layer.Idle"), 1f, "Idle", idle is null ? [] : [idle]),
            new(clip, Animator.StringToHash("Walk"), Animator.StringToHash("Base Layer.Walk"), 1f, "Walk", walk is null ? [] : [walk]),
        ], 0);
    }

    private static Animator Attach(RuntimeAnimatorController controller)
    {
        var animator = new GameObject("AnimatorBehaviourTest").AddComponent<Animator>();
        animator.runtimeAnimatorController = controller;
        return animator;
    }

    private static readonly List<string> Events = [];

    private sealed class Recorder : StateMachineBehaviour
    {
        public int Count;
        public string LastClip = "";
        public override void OnStateEnter(Animator animator, AnimatorStateInfo stateInfo, int layerIndex)
        {
            Events.Add("enter:" + (stateInfo.IsName("Idle") ? "Idle" : "Walk"));
            LastClip = animator.GetCurrentAnimatorClipInfo(0).FirstOrDefault().clip?.name ?? "";
        }
        public override void OnStateUpdate(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) => Events.Add("update:" + (stateInfo.IsName("Idle") ? "Idle" : "Walk"));
        public override void OnStateExit(Animator animator, AnimatorStateInfo stateInfo, int layerIndex) => Events.Add("exit:" + (stateInfo.IsName("Idle") ? "Idle" : "Walk"));
    }
}
