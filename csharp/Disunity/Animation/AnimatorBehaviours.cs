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
        var prior = animator.PreviousBehaviourState;
        if (prior == 0) Invoke(animator, info, State(animator, info.fullPathHash), 0);
        else if (prior == info.fullPathHash) Invoke(animator, info, State(animator, info.fullPathHash), 1);
        else
        {
            Invoke(animator, animator.PreviousBehaviourInfo, State(animator, prior), 2);
            Invoke(animator, info, State(animator, info.fullPathHash), 0);
        }
        animator.SetBehaviourState(info);
    }

    private static StateMachineBehaviour[] State(Animator animator, int hash) =>
        animator.GetBehaviours(hash, 0);

    private static void Invoke(Animator animator, AnimatorStateInfo info, StateMachineBehaviour[] behaviours, int message)
    {
        foreach (var behaviour in behaviours)
        {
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
    }
}
