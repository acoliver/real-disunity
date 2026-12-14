using Disunity.Hosting;
using Disunity.Native;

// Only byte-contract tests use this reader. Ordinary work assertions use GraphicsProbe.
internal static unsafe class PublicGraphicsSnapshotBytes
{
    internal static byte[] Snapshot(ulong world)
    {
        uint length;
        DisunityHost.ThrowIfError(NativeBindings.disunity_graphics_snapshot(world, 0, null, 0, &length));
        var bytes = new byte[length];
        fixed (byte* pointer = bytes)
            DisunityHost.ThrowIfError(NativeBindings.disunity_graphics_snapshot(world, 0, pointer, length, &length));
        return bytes;
    }

    internal static int Count(byte[] frame, string tag, ReadOnlySpan<byte> value)
    {
        var section = SnapshotEnvelope.Read(frame).Require(tag, Version(tag)).Payload.Span;
        var count = 0;
        for (var offset = 0; offset + value.Length <= section.Length; offset++)
            if (section.Slice(offset, value.Length).SequenceEqual(value)) count++;
        return count;
    }

    internal static byte[] SectionBytes(byte[] frame, string tag) => SnapshotEnvelope.Read(frame).Require(tag, Version(tag)).Payload.ToArray();

    private static ushort Version(string tag) => tag switch
    {
        "GLOB" or "CBUF" or "MATL" => 1,
        "WORK" => 3,
        _ => throw new ArgumentOutOfRangeException(nameof(tag)),
    };
}
