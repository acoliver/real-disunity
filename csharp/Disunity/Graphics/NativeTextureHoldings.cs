namespace UnityEngine;

/// <summary>Tracks native main-memory texture bytes, excluding GPU memory and each managed texture copy.</summary>
internal static class NativeTextureHoldings
{
    private sealed class Record(WeakReference<Texture> texture, long bytes, bool readable, bool destroyed)
    {
        internal WeakReference<Texture> Texture = texture;
        internal long Bytes = bytes;
        internal bool Readable = readable;
        internal bool Destroyed = destroyed;
    }

    private static readonly Dictionary<ulong, Record> Records = new();

    internal static void Store(ulong identity, Texture texture, int bytes)
    {
        lock (Records)
        {
            Records[identity] = new Record(new WeakReference<Texture>(texture), bytes, texture.isReadable, texture.AssetDestroyed);
        }
    }

    internal static void BecameUnreadable(ulong identity)
    {
        lock (Records)
        {
            if (Records.TryGetValue(identity, out var record)) record.Readable = false;
        }
    }

    internal static void Destroy(ulong identity)
    {
        lock (Records)
        {
            if (Records.TryGetValue(identity, out var record)) record.Destroyed = true;
        }
    }

    internal static KeyValuePair<string, (long Count, long Bytes)>[] Snapshot()
    {
        lock (Records)
        {
            var totals = new Dictionary<string, (long Count, long Bytes)>(StringComparer.Ordinal);
            foreach (var record in Records.Values)
            {
                var life = record.Destroyed ? "destroyed" : record.Texture.TryGetTarget(out _) ? "alive" : "collected";
                var name = $"native_textures|{(record.Readable ? "readable" : "unreadable")}|{life}";
                var total = totals.GetValueOrDefault(name);
                totals[name] = (total.Count + 1, total.Bytes + record.Bytes);
            }
            return totals.ToArray();
        }
    }

    internal static void Clear()
    {
        lock (Records) Records.Clear();
    }
}
