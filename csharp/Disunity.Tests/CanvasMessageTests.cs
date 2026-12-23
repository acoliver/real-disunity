using Disunity.Hosting;
using UnityEngine;

/// <summary>Who hears OnCanvasGroupChanged and OnCanvasHierarchyChanged. Old World's UI overrides both: a clip mask
/// follows its visibility on the group message and a raycast target registers itself on the hierarchy message, so a
/// panel keeps drawing through a mask or keeps its stale hit list when the messages never arrive. Each case runs in
/// its own world so one failing expectation does not hide the rest.</summary>
internal static class CanvasMessageTests
{
    private sealed class GroupWatcher : MonoBehaviour
    {
        public int Groups;
        private void OnCanvasGroupChanged() => Groups++;
    }

    private sealed class CloneWatcher : MonoBehaviour
    {
        public int Groups;
        private void OnCanvasGroupChanged() => Groups++;
    }

    private sealed class CanvasWatcher : MonoBehaviour
    {
        public int Hierarchy;
        public int Parents;
        private void OnCanvasHierarchyChanged() => Hierarchy++;
        private void OnTransformParentChanged() => Parents++;
    }

    private sealed class Thrower : MonoBehaviour
    {
        private void OnCanvasGroupChanged() => throw new InvalidOperationException("the handler failed");
    }

    private sealed class CanvasThrower : MonoBehaviour
    {
        private void OnCanvasHierarchyChanged() => throw new InvalidOperationException("the handler failed");
    }

    private static readonly Action[] Cases =
    [
        ReparentAcrossCanvases, ReparentWithinCanvas, CanvasToggledOnAnAncestor, CanvasAddedAndDestroyed,
        GroupProperties, GroupEnabled, GroupAddedAndDestroyed, ReparentUnderAndOutOfGroups,
        DisabledAndInactiveAreNotTold, ThrowingHandlerKeepsTheOthers, CanvasThrowingHandlerKeepsTheOthers,
        ClonedGroupUnderGroup, ClonedCanvasUnderCanvas, CanvasAddedOnAnAncestor, GroupAddedOnAnAncestor,
    ];

    [ManagedTest("CanvasMessageTests.Run", Library = LibraryUse.Before, InFullRun = true, Order = 265)]

    public static void Run()
    {
        foreach (var test in Cases)
        {
            DisunityHost.LoadWorld();
            try
            {
                test();
                Console.WriteLine($"PASS: {test.Method.Name}");
            }
            catch (Exception error)
            {
                Console.Error.WriteLine($"FAIL: {test.Method.Name}: {error.Message}");
            }
            finally { DisunityHost.UnloadWorld(); }
        }
    }

    private static void ReparentAcrossCanvases()
    {
        var first = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var second = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var moved = DisunityHost.CreateGameObject().AddComponent<RectTransform>();
        var leaf = DisunityHost.CreateGameObject();
        leaf.transform.SetParent(moved.transform, false);
        var own = moved.gameObject.AddComponent<CanvasWatcher>();
        var below = leaf.AddComponent<CanvasWatcher>();

        moved.SetParent(first.transform, false);
        Expect.Equal(1, own.Hierarchy, "moving under a canvas tells the moved object its canvas hierarchy changed");
        Expect.Equal(1, below.Hierarchy, "and every descendant below it");
        Expect.Equal(1, own.Parents, "the transform parent message still arrives");

        moved.SetParent(second.transform, false);
        Expect.Equal(2, own.Hierarchy, "moving into a different canvas tells it again");
        Expect.Equal(2, below.Hierarchy, "and its descendants");
        Expect.Equal(2, own.Parents, "and the transform parent message arrives again");
    }

    private static void ReparentWithinCanvas()
    {
        var canvas = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var holder = DisunityHost.CreateGameObject();
        holder.transform.SetParent(canvas.transform, false);
        var moved = DisunityHost.CreateGameObject();
        moved.transform.SetParent(holder.transform, false);
        var watcher = moved.AddComponent<CanvasWatcher>();

        var other = DisunityHost.CreateGameObject();
        other.transform.SetParent(canvas.transform, false);
        moved.transform.SetParent(other.transform, false);
        Expect.Equal(0, watcher.Hierarchy, "reparenting within one canvas sends no canvas hierarchy change");
        Expect.Equal(1, watcher.Parents, "the transform parent message still arrives once");
    }

    private static void CanvasToggledOnAnAncestor()
    {
        var canvas = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(canvas.transform, false);
        var watcher = child.AddComponent<CanvasWatcher>();

        canvas.enabled = false;
        Expect.Equal(1, watcher.Hierarchy, "disabling a canvas above an object changes its hierarchy");
        Expect.That(canvas, "the canvas component stays");
        canvas.enabled = true;
        Expect.Equal(2, watcher.Hierarchy, "enabling it again changes it back");
    }

    private static void CanvasAddedAndDestroyed()
    {
        var root = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(root.transform, false);
        var watcher = child.AddComponent<CanvasWatcher>();
        Expect.Equal(0, watcher.Hierarchy, "nothing arrived before the changes");

        var nested = DisunityHost.CreateGameObject();
        nested.transform.SetParent(child.transform, false);
        var canvas = nested.AddComponent<Canvas>();
        Expect.Equal(0, watcher.Hierarchy, "a canvas added below the object is not above it, so it changes nothing");
        var nestedWatcher = nested.AddComponent<CanvasWatcher>();
        Expect.Equal(0, nestedWatcher.Hierarchy, "and the canvas object itself, which the canvas is on, stays");

        canvas.enabled = false;
        Expect.Equal(0, watcher.Hierarchy, "disabling the canvas below changes nothing above it");
        Expect.Equal(1, nestedWatcher.Hierarchy, "but it changes the hierarchy of the object it is on");
        canvas.enabled = true;
        Expect.Equal(2, nestedWatcher.Hierarchy, "enabling it again changes it");

        UnityEngine.Object.Destroy(canvas);
        DisunityHost.Step(0.01f);
        Expect.Equal(3, nestedWatcher.Hierarchy, "destroying the canvas changes it back");
        var again = nested.AddComponent<Canvas>();
        Expect.Equal(4, nestedWatcher.Hierarchy, "a second canvas changes it");
        UnityEngine.Object.DestroyImmediate(again);
        Expect.Equal(5, nestedWatcher.Hierarchy, "destroying a canvas immediately changes it at once");
        DisunityHost.Step(0.01f);
        Expect.Equal(5, nestedWatcher.Hierarchy, "and once only");

        var above = root.AddComponent<Canvas>();
        Expect.Equal(1, watcher.Hierarchy, "adding a canvas above the object changes its hierarchy");
        above.enabled = false;
        Expect.Equal(2, watcher.Hierarchy, "disabling it again changes it");
        above.enabled = true;
        Expect.Equal(3, watcher.Hierarchy, "and enabling it");
    }

    private static void GroupProperties()
    {
        var owner = DisunityHost.CreateGameObject();
        var group = owner.AddComponent<CanvasGroup>();
        var watcher = owner.AddComponent<GroupWatcher>();

        group.alpha = 0.5f;
        Expect.Equal(1, watcher.Groups, "setting alpha tells the scripts on the group's object");
        group.alpha = 0.5f;
        Expect.Equal(1, watcher.Groups, "setting a property to its current value sends nothing");
        group.interactable = false;
        Expect.Equal(2, watcher.Groups, "interactable change");
        group.interactable = false;
        Expect.Equal(2, watcher.Groups, "a no-op set sends nothing");
        group.blocksRaycasts = false;
        Expect.Equal(3, watcher.Groups, "blocksRaycasts change");
        group.ignoreParentGroups = true;
        Expect.Equal(4, watcher.Groups, "ignoreParentGroups change");
    }

    private static void GroupEnabled()
    {
        var owner = DisunityHost.CreateGameObject();
        var group = owner.AddComponent<CanvasGroup>();
        var watcher = owner.AddComponent<GroupWatcher>();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(owner.transform, false);
        var below = child.AddComponent<GroupWatcher>();

        group.enabled = false;
        Expect.Equal(1, watcher.Groups, "disabling the group tells its object");
        Expect.Equal(1, below.Groups, "and every descendant");
        group.enabled = false;
        Expect.Equal(1, watcher.Groups, "disabling it twice sends one message");
        group.enabled = true;
        Expect.Equal(2, watcher.Groups, "enabling it tells them again");
    }

    private static void GroupAddedAndDestroyed()
    {
        var owner = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(owner.transform, false);
        var watcher = owner.AddComponent<GroupWatcher>();
        var below = child.AddComponent<GroupWatcher>();

        owner.AddComponent<CanvasGroup>();
        Expect.Equal(1, watcher.Groups, "adding a group tells the scripts on its object");
        Expect.Equal(1, below.Groups, "and its descendants");
        UnityEngine.Object.Destroy(owner.GetComponent<CanvasGroup>()!);
        DisunityHost.Step(0.01f);
        Expect.Equal(2, watcher.Groups, "destroying the group tells them again");

        var group = owner.AddComponent<CanvasGroup>();
        Expect.Equal(3, below.Groups, "a second group tells the descendants");
        UnityEngine.Object.DestroyImmediate(group);
        Expect.Equal(4, watcher.Groups, "destroying a group immediately tells its object at once");
        Expect.Equal(4, below.Groups, "and its descendants");
        DisunityHost.Step(0.01f);
        Expect.Equal(4, watcher.Groups, "and once only");
    }

    private static void ReparentUnderAndOutOfGroups()
    {
        var group = DisunityHost.CreateGameObject().AddComponent<CanvasGroup>();
        var moved = DisunityHost.CreateGameObject();
        var watcher = moved.AddComponent<GroupWatcher>();

        moved.transform.SetParent(group.transform, false);
        Expect.Equal(1, watcher.Groups, "reparenting under a group tells the moved subtree");
        moved.transform.SetParent(null, false);
        Expect.Equal(2, watcher.Groups, "and out from under it");
    }

    private static void DisabledAndInactiveAreNotTold()
    {
        var owner = DisunityHost.CreateGameObject();
        var group = owner.AddComponent<CanvasGroup>();
        var disabled = owner.AddComponent<GroupWatcher>();
        disabled.enabled = false;
        var quiet = DisunityHost.CreateGameObject();
        quiet.transform.SetParent(owner.transform, false);
        quiet.SetActive(false);
        var inactive = quiet.AddComponent<GroupWatcher>();

        group.alpha = 0.25f;
        Expect.Equal(0, disabled.Groups, "a disabled script is told nothing");
        Expect.Equal(0, inactive.Groups, "a script on an inactive object is told nothing");

        var canvasOwner = DisunityHost.CreateGameObject();
        var canvas = canvasOwner.AddComponent<Canvas>();
        var disabledCanvas = canvasOwner.AddComponent<CanvasWatcher>();
        disabledCanvas.enabled = false;
        canvas.enabled = false;
        Expect.Equal(0, disabledCanvas.Hierarchy, "a disabled script hears no canvas change either");
    }

    private static void ThrowingHandlerKeepsTheOthers()
    {
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<Thrower>();
        var after = owner.AddComponent<GroupWatcher>();
        var reported = DisunityHost.ScriptExceptionCount;

        var group = owner.AddComponent<CanvasGroup>();
        Expect.Equal(reported + 1, DisunityHost.ScriptExceptionCount, "a throwing handler is reported once");
        Expect.Equal(1, after.Groups, "the scripts after it are still told");
        Expect.That(group != null, "the group the handler threw inside stays");
    }

    private static void ClonedGroupUnderGroup()
    {
        var group = DisunityHost.CreateGameObject().AddComponent<CanvasGroup>();
        var clone = UnityEngine.Object.Instantiate(group.gameObject).GetComponent<CanvasGroup>()!;
        Expect.That(clone && !clone.Equals(group), "the clone is a group of its own");
        var watcher = DisunityHost.CreateGameObject().AddComponent<CloneWatcher>();

        watcher.transform.SetParent(group.transform, false);
        Expect.Equal(1, watcher.Groups, "a moved object under a group hears the group change");
        clone.alpha = 0.25f;
        Expect.Equal(1, watcher.Groups, "changing the clone's group leaves the moved object alone");
    }

    private static void ClonedCanvasUnderCanvas()
    {
        var canvas = DisunityHost.CreateGameObject().AddComponent<Canvas>();
        var clone = UnityEngine.Object.Instantiate(canvas.gameObject).GetComponent<Canvas>()!;
        Expect.That(clone && !clone.Equals(canvas), "the clone is a canvas of its own");
        var child = DisunityHost.CreateGameObject();
        var watcher = child.AddComponent<CanvasWatcher>();

        child.transform.SetParent(clone.transform, false);
        Expect.Equal(1, watcher.Hierarchy, "moving under the cloned canvas tells the moved object");
        child.transform.SetParent(null, false);
        Expect.Equal(2, watcher.Hierarchy, "and out from under it");
    }

    private static void CanvasThrowingHandlerKeepsTheOthers()
    {
        var owner = DisunityHost.CreateGameObject();
        owner.AddComponent<CanvasThrower>();
        var after = owner.AddComponent<CanvasWatcher>();
        var reported = DisunityHost.ScriptExceptionCount;

        owner.AddComponent<Canvas>();
        Expect.Equal(reported + 1, DisunityHost.ScriptExceptionCount, "a throwing handler is reported once");
        Expect.Equal(1, after.Hierarchy, "the scripts after it are still told");
    }

    private static void CanvasAddedOnAnAncestor()
    {
        var root = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(root.transform, false);
        var watcher = child.AddComponent<CanvasWatcher>();

        root.AddComponent<Canvas>();
        Expect.Equal(1, watcher.Hierarchy, "a canvas added on an ancestor changes the hierarchy below it");
    }

    private static void GroupAddedOnAnAncestor()
    {
        var root = DisunityHost.CreateGameObject();
        var child = DisunityHost.CreateGameObject();
        child.transform.SetParent(root.transform, false);
        var watcher = child.AddComponent<GroupWatcher>();

        root.AddComponent<CanvasGroup>();
        Expect.Equal(1, watcher.Groups, "a group added on an ancestor changes the group state below it");
    }
}
