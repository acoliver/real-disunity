using Disunity.Native;
using UnityEngine;

namespace Disunity.Hosting;

public static partial class DisunityHost
{
    internal static uint InputPhase { get; private set; }
    public static void PushKey(double timestamp, KeyCode key, bool pressed) => PushInput(timestamp, 0, (uint)key, pressed ? 1 : 0);
    public static void PushFocus(double timestamp, bool focused) => PushInput(timestamp, 2, 0, focused ? 1 : 0);
    public static void PushAxis(double timestamp, string axis, float value) => PushInput(timestamp, 1,
        AxisId(axis), value);
    private static void PushInput(double timestamp, uint kind, uint code, float value)
    {
        if (!double.IsFinite(timestamp) || timestamp < 0) throw new ArgumentOutOfRangeException(nameof(timestamp));
        ThrowIfError(NativeBindings.disunity_input_push(WorldHandle, checked((ulong)Math.Round(timestamp * 1_000_000_000)), 1_000_000_000, kind, code, value));
    }

    internal static void PushPointer(double timestamp, uint kind, uint code, double x, double y)
    {
        if (!double.IsFinite(timestamp) || timestamp < 0) throw new ArgumentOutOfRangeException(nameof(timestamp));
        ThrowIfError(NativeBindings.disunity_input_pointer_push(WorldHandle,
            checked((ulong)Math.Round(timestamp * 1_000_000_000)), 1_000_000_000, kind, code, x, y));
    }

    internal static unsafe (double X, double Y, uint State, double WheelX, double WheelY) Pointer(uint button)
    {
        if (!IsLoaded) return (0, 0, 0, 0, 0);
        double* position = stackalloc double[2];
        double* wheel = stackalloc double[2];
        uint state;
        ThrowIfError(NativeBindings.disunity_input_pointer_read(WorldHandle, InputPhase, button, position, &state, wheel));
        return (position[0], position[1], state, wheel[0], wheel[1]);
    }
}
