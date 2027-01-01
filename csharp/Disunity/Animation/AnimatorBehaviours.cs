using Disunity.Hosting;

namespace UnityEngine;

internal static class AnimatorBehaviours
{
    private static readonly List<Animator> Active = [];
    internal readonly record struct StateCopies(int Hash, StateMachineBehaviour[] Items);

    internal static StateCopies[] Copy(RuntimeAnimatorController? controller)
    {
        if (controller is null) return [];
        return controller.PlayStates().Select(state => new StateCopies(state.FullPathHash,
            (state.Behaviours ?? []).Select(behaviour => (StateMachineBehaviour)DisunityHost.CloneAsset(behaviour)).ToArray())).ToArray();
    }

    internal static void Set(Animator animator, StateCopies[] states)
    {
        Active.Remove(animator);
        Release(animator.BehaviourStates);
        animator.SetBehaviourStates(states);
        if (states.Any(state => state.Items.Length != 0)) Active.Add(animator);
    }

    internal static void Forget(Animator animator)
    {
        Active.Remove(animator);
        Release(animator.BehaviourStates);
        animator.SetBehaviourStates([]);
    }

    private static void Release(StateCopies[] states)
    {
        foreach (var behaviour in states.SelectMany(state => state.Items)) Object.Destroy(behaviour);
    }

    internal static void Clear() => Active.Clear();

    internal static void Evaluate()
    {
        foreach (var animator in Active.ToArray())
        {
            if (animator.Destroyed) Forget(animator);
            else if (animator.enabled && animator.gameObject.activeInHierarchy) Evaluate(animator);
            else animator.ResetBehaviourState();
        }
    }

    private static void Evaluate(Animator animator)
    {
        var info = animator.GetCurrentAnimatorStateInfo(0);
        if (info.fullPathHash == 0) return;
        var states = animator.BehaviourStates;
        var prior = animator.PreviousBehaviourState;
        var priorInfo = animator.PreviousBehaviourInfo;
        animator.SetBehaviourState(info);
        if (prior == 0)
        {
            Invoke(animator, info, State(animator, info.fullPathHash), 0, states);
        }
        else if (prior == info.fullPathHash)
        {
            Invoke(animator, info, State(animator, info.fullPathHash), 1, states);
        }
        else if (Invoke(animator, priorInfo, State(animator, prior), 2, states))
        {
            Invoke(animator, info, State(animator, info.fullPathHash), 0, states);
        }
    }

    private static StateMachineBehaviour[] State(Animator animator, int hash) =>
        animator.GetBehaviours(hash, 0);

    private static bool Invoke(Animator animator, AnimatorStateInfo info,
        StateMachineBehaviour[] behaviours, int message, StateCopies[] states)
    {
        foreach (var behaviour in behaviours)
        {
            if (!IsCurrent(animator, states)) return false;
            try
            {
                if (message == 0) behaviour.OnStateEnter(animator, info, 0);
                else if (message == 1) behaviour.OnStateUpdate(animator, info, 0);
                else behaviour.OnStateExit(animator, info, 0);
            }
            catch (Exception error) when (DisunityHost.IsGameException(error))
            {
                DisunityHost.ReportScriptException(error, behaviour);
            }
        }
        return IsCurrent(animator, states);
    }

    private static bool IsCurrent(Animator animator, StateCopies[] states) =>
        !animator.Destroyed && ReferenceEquals(animator.BehaviourStates, states);
}
