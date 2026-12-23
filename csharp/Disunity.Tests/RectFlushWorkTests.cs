using Disunity.Hosting;
using UnityEngine;

internal static class RectFlushWorkTests
{
    private sealed class Watcher : MonoBehaviour
    {
        internal Action? Changed;
        private void OnRectTransformDimensionsChange() => Changed?.Invoke();
    }

    private sealed record Sample(string Name, int[] Counts, int[] Calls, int[] Expected);

    [ManagedTest("rect-flush-work", Library = LibraryUse.Before, InFullRun = true, Order = 23, Members = ["RectFlushWorkTests.Run"])]
    internal static void Run()
    {
        DisunityHost.LoadWorld();
        try
        {
            var calls = new List<int>();
            var parent = Populate(calls);
            var changed = Child(parent, stretched: false);
            Watch(changed, calls, 101);
            Watch(changed, calls, 102);
            Watch(Child(parent, stretched: true), calls, 103);
            Watch(Child(parent, stretched: false), calls, 104);
            var unrelated = new GameObject();
            Canvas.ForceUpdateCanvases();
            unrelated.transform.position = Vector3.one;
            var pose = Measure("unrelated pose", calls);
            unrelated.SetActive(false);
            var activity = Measure("unrelated activity", calls);
            changed.sizeDelta = new(30, 10);
            var one = Measure("one rect", calls, 101, 102);
            parent.sizeDelta = new(210, 100);
            var parentResize = Measure("parent resize", calls, 103);
            changed.sizeDelta = new(50, 10);
            Canvas.ForceUpdateCanvases(); // Establish a new delivered baseline, then coalesce two writes.
            changed.sizeDelta = new(60, 10);
            changed.sizeDelta = new(50, 10);
            var reverted = Measure("reverted size", calls);
            Verify(pose, activity, one, parentResize, reverted);
        }
        finally { DisunityHost.UnloadWorld(); }
    }

    private static RectTransform Populate(List<int> calls)
    {
        RectTransform parent = null!;
        for (int i = 0; i < 4; i++)
        {
            parent = new GameObject().AddComponent<RectTransform>();
            parent.gameObject.AddComponent<Canvas>().renderMode = RenderMode.WorldSpace;
            parent.sizeDelta = new(100, 100);
            for (int j = 0; j < 25; j++) Watch(Child(parent, stretched: false), calls, 25 * i + j);
        }
        return parent;
    }

    private static RectTransform Child(RectTransform parent, bool stretched)
    {
        var child = new GameObject().AddComponent<RectTransform>();
        child.SetParent(parent, false);
        child.SetLayout(Vector2.zero, stretched ? Vector2.one : Vector2.zero, Vector2.zero, new(10, 10), Vector2.zero);
        return child;
    }

    private static void Watch(RectTransform rect, List<int> calls, int id) =>
        rect.gameObject.AddComponent<Watcher>().Changed = () => calls.Add(id);

    private static Sample Measure(string name, List<int> calls, params int[] expected)
    {
        calls.Clear();
        var counts = new int[(int)RectFlushWork.Count];
        var flushes = 0;
        RectFlushStats.Observe = flush =>
        {
            flushes++;
            for (int i = 0; i < counts.Length; i++) counts[i] += flush[i];
        };
        try { Canvas.ForceUpdateCanvases(); }
        finally { RectFlushStats.Observe = null; }
        Expect.Equal(2, flushes, "each canvas update reports two flushes");
        Console.WriteLine($"Rect flush {name} (probes/queued/visits/reads/misses/callbacks): {string.Join('/', counts)}");
        return new(name, counts, calls.ToArray(), expected);
    }

    private static void Verify(params Sample[] samples)
    {
        var violations = new List<string>();
        foreach (var sample in samples)
        {
            Expect.Sequence(sample.Expected, sample.Calls, sample.Name);
            var work = sample.Counts;
            int n = sample.Expected.Length;
            if (work[0] > (n == 0 ? 0 : 1) || work[1] != n || work[2] != n || work[3] != n || work[4] > Math.Min(n, 1) || work[5] != n)
                violations.Add(sample.Name);
        }
        Expect.Sequence(Array.Empty<string>(), violations, "dimension flush work is confined to rectangles with a new size");
    }
}
