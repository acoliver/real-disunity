using Disunity.Hosting;
using UnityEngine;
using EngineObject = UnityEngine.Object;

/// <summary>An object destroyed by another object's OnDisable or OnDestroy, while the frame's cleanup runs, must not
/// read as destroyed in a later canvas update while its own OnDisable, which unregisters it from a mask's clip list,
/// has not run. A panel that destroys its rows from its own OnDestroy (rows that live elsewhere in the hierarchy)
/// is the shape. A walker reads every registered row's CanvasRenderer in willRenderCanvases, as a mask's clipping
/// walk does, and counts ObjectDisposedException.</summary>
internal static class CleanupDestroyCanvasTests
{
    private sealed class Row : MonoBehaviour
    {
        public static readonly List<Row> Entries = new();
        private void OnEnable() => Entries.Add(this);
        private void OnDisable() => Entries.Remove(this);
    }

    private sealed class Panel : MonoBehaviour
    {
        public GameObject? Owned;
        public bool FromDisable;
        public bool Immediate;
        private void OnDisable() { if (FromDisable) Drop(); }
        private void OnDestroy() { if (!FromDisable) Drop(); }
        private void Drop()
        {
            if (Owned is null) return;
            if (Immediate) EngineObject.DestroyImmediate(Owned); else EngineObject.Destroy(Owned);
        }
    }

    private sealed class Walker
    {
        public int Failures;
        public string? First;
        public void Run()
        {
            foreach (var row in Row.Entries.ToArray())
            {
                try { var r = row.GetComponent<CanvasRenderer>()!; _ = r.GetColor(); r.SetColor(Color.red); }
                catch (ObjectDisposedException error) { Failures++; First ??= error.Message; }
            }
        }
    }

    [ManagedTest("cleanup-destroy-canvas", Library = LibraryUse.Before, InFullRun = true, Order = 270)]
    public static void Run()
    {
        DisunityHost.LoadWorld();
        var failures = new List<string>();
        try
        {
            foreach (var fromDisable in new[] { false, true })
            foreach (var immediate in new[] { false, true })
            foreach (var nested in new[] { false, true })
                Case(fromDisable, immediate, nested, failures);
        }
        finally { DisunityHost.UnloadWorld(); }
        if (failures.Count != 0) throw new InvalidOperationException(string.Join("\n", failures));
        Console.WriteLine("PASS: an object destroyed during cleanup stays readable until its OnDisable runs");
    }

    private static void Case(bool fromDisable, bool immediate, bool nested, List<string> failures)
    {
        var name = $"{(fromDisable ? "OnDisable" : "OnDestroy")} {(immediate ? "DestroyImmediate" : "Destroy")} {(nested ? "nested row" : "row")}";
        Row.Entries.Clear();
        var row = new GameObject("row");
        var holder = row;
        if (nested)
        {
            holder = new GameObject("row child");
            holder.transform.SetParent(row.transform, false);
        }
        holder.AddComponent<Row>();
        holder.AddComponent<CanvasRenderer>();
        var panel = new GameObject("panel").AddComponent<Panel>();
        (panel.Owned, panel.FromDisable, panel.Immediate) = (row, fromDisable, immediate);
        DisunityHost.Step(0.01f);
        var walker = new Walker();
        Canvas.WillRenderCanvases handler = walker.Run;
        Canvas.willRenderCanvases += handler;
        try
        {
            EngineObject.Destroy(panel.gameObject);
            for (var frame = 0; frame < 4; frame++) DisunityHost.Step(0.01f);
        }
        finally { Canvas.willRenderCanvases -= handler; }
        var stale = Row.Entries.Count;
        var ok = walker.Failures == 0 && stale == 0;
        Console.WriteLine($"CASE {(ok ? "PASS" : "FAIL")}: {name}: exceptions={walker.Failures} still registered={stale}{(walker.First is null ? "" : " first=" + walker.First)}");
        if (!ok) failures.Add(name);
        Row.Entries.Clear();
    }
}
