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

    /// <summary>Queues text the window committed, read by <see cref="Input.inputString"/> in the frame that receives it.</summary>
    public static unsafe void PushText(double timestamp, string text)
    {
        var bytes = System.Text.Encoding.UTF8.GetBytes(text);
        fixed (byte* data = bytes)
            ThrowIfError(NativeBindings.disunity_input_text_push(WorldHandle, InputNanos(timestamp), 1_000_000_000, 2, data, checked((uint)bytes.Length)));
    }

    /// <summary>Queues the IME text being composed, with its cursor as UTF-8 byte offsets when the platform gives one.</summary>
    public static unsafe void PushPreedit(double timestamp, string text, (uint Start, uint End)? cursor)
    {
        var bytes = System.Text.Encoding.UTF8.GetBytes(text);
        uint* range = stackalloc uint[2];
        if (cursor is { } value) (range[0], range[1]) = (value.Start, value.End);
        fixed (byte* data = bytes)
            ThrowIfError(NativeBindings.disunity_input_preedit_push(WorldHandle, InputNanos(timestamp), 1_000_000_000, data,
                checked((uint)bytes.Length), cursor is null ? null : range));
    }

    private static ulong InputNanos(double timestamp)
    {
        if (!double.IsFinite(timestamp) || timestamp < 0) throw new ArgumentOutOfRangeException(nameof(timestamp));
        return checked((ulong)Math.Round(timestamp * 1_000_000_000));
    }

    internal static string CommittedText() => ReadText(preedit: false);
    internal static string CompositionText() => ReadText(preedit: true);

    // A capacity probe reports the length; the second call copies it whole.
    private static unsafe string ReadText(bool preedit)
    {
        if (!IsLoaded) return "";
        uint length;
        // A capacity probe returns the budget code (2) and the byte count when there is text, success when there is none.
        const int budget = 2;
        var probe = Read(null, 0, &length);
        if (probe.code == 0) return "";
        if (probe.code != budget) ThrowIfError(probe);
        var bytes = new byte[length];
        fixed (byte* data = bytes) ThrowIfError(Read(data, length, &length));
        return System.Text.Encoding.UTF8.GetString(bytes);

        DisunityResult Read(byte* output, uint capacity, uint* written) => preedit
            ? NativeBindings.disunity_input_preedit_read(WorldHandle, InputPhase, output, capacity, written)
            : NativeBindings.disunity_input_text_read(WorldHandle, InputPhase, output, capacity, written);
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
