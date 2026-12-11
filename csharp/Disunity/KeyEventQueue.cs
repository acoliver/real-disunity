using Disunity.Hosting;

namespace UnityEngine;

/// <summary>One key's state in the frame's native projection: held, went down, went up.</summary>
internal readonly record struct KeyEdge(KeyCode Key, bool Held, bool Down, bool Up);

/// <summary>The current frame's keyboard events, built once per frame on first use from the frame's input and
/// popped by <see cref="Event.PopEvent"/>. Keyed on the native clock frame and the world handle, so a frame
/// advance or a new world rebuilds it. Every event carries the Shift, Control, Alt and Command modifiers held
/// at the frame, left or right variant counting.</summary>
internal static class KeyEventQueue
{
    private readonly record struct Stamp(ulong World, uint Frame);

    private static Stamp _stamp;
    private static Queue<Event>? _pending;

    internal static int Count
    {
        get
        {
            Ensure();
            return _pending!.Count;
        }
    }

    internal static bool Pop(Event target)
    {
        Ensure();
        if (_pending!.Count == 0) return false;
        target.Replace(_pending.Dequeue());
        return true;
    }

    private static void Ensure()
    {
        var world = DisunityHost.WorldHandle;
        if (world == 0)
        {
            _pending = new Queue<Event>();
            _stamp = default;
            return;
        }
        var stamp = new Stamp(world, Time.Frame);
        if (_pending is not null && _stamp == stamp) return;
        _pending = Build(Input.KeyEdges());
        _stamp = stamp;
    }

    private static Queue<Event> Build(KeyEdge[] keys)
    {
        var modifiers = ModifiersOf(keys);
        var queued = new Queue<Event>();
        foreach (var key in keys.Where(entry => entry.Down))
            queued.Enqueue(new Event { type = EventType.KeyDown, keyCode = key.Key, modifiers = modifiers });
        foreach (var character in Input.inputString)
            queued.Enqueue(new Event { type = EventType.KeyDown, character = character, modifiers = modifiers });
        foreach (var key in keys.Where(entry => entry.Up))
            queued.Enqueue(new Event { type = EventType.KeyUp, keyCode = key.Key, modifiers = modifiers });
        return queued;
    }

    private static EventModifiers ModifiersOf(KeyEdge[] keys)
    {
        var modifiers = EventModifiers.None;
        foreach (var key in keys.Where(entry => entry.Held))
            modifiers |= key.Key switch
            {
                KeyCode.LeftShift or KeyCode.RightShift => EventModifiers.Shift,
                KeyCode.LeftControl or KeyCode.RightControl => EventModifiers.Control,
                KeyCode.LeftAlt or KeyCode.RightAlt => EventModifiers.Alt,
                KeyCode.LeftCommand or KeyCode.RightCommand => EventModifiers.Command,
                _ => EventModifiers.None,
            };
        return modifiers;
    }
}
