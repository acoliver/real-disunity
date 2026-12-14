using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using System.Runtime.ExceptionServices;
using System.Text;
using Disunity.Hosting;
using UnityEngine;
using UnityEngine.Rendering;

// Rows and their slices are borrowed only while Receive runs. No managed caller holds a native
// pointer after its synchronous take, and the host is scoped to the managed test invocation.
internal static unsafe partial class GraphicsProbe
{
    internal static delegate* unmanaged[Cdecl]<ulong, uint, nint, delegate* unmanaged[Cdecl]<nint, uint, void*, int>, int> TakeFromHost;

    internal static bool IsHosted => TakeFromHost != null;
    private static Exception? _flushFailure;

    internal static void CaptureFlushFailure(Exception error) => _flushFailure ??= error;

    internal static void ThrowFlushFailure()
    {
        var error = _flushFailure;
        _flushFailure = null;
        if (error is not null) ExceptionDispatchInfo.Throw(error);
    }

    [Flags]
    internal enum Sections : uint { Work = 1, Globals = 2, MaterialBuffers = 4 }

    internal sealed class Frame
    {
        internal readonly List<ManagedWork> Work = [];
        internal readonly List<ComputeTestSupport.Entry> Globals = [];
        internal readonly Dictionary<ulong, Dictionary<string, ulong>> Materials = [];
        internal readonly Dictionary<ulong, byte[]> Buffers = [];
        internal Exception? Error;
    }

    private readonly record struct View<T>(nint Pointer, nuint Length) where T : unmanaged
    {
        internal ReadOnlySpan<T> Span => new((void*)Pointer, checked((int)Length));
        internal T[] Copy() => Span.ToArray();
    }

    private readonly record struct MaterialBinding(ulong Material, ulong Buffer, View<byte> Name);
    private readonly record struct Buffer(ulong Id, View<byte> Contents);
    private readonly record struct Property(View<byte> Name, View<float> Values, Reference Resource,
        View<byte> GlobalName, uint Kind, int Int)
    {
        internal ComputeTestSupport.Entry Value => new(Text(Name), Kind, Resource.SourceKind, Resource.Id, Int, Values.Copy());
    }

    internal static Frame Observe(Sections sections, ulong? world = null)
    {
        if (TakeFromHost == null)
            throw new InvalidOperationException("run live graphics tests through the Rust managed test executable");
        var frame = new Frame();
        var handle = GCHandle.Alloc(frame);
        try
        {
            var status = TakeFromHost(world ?? DisunityHost.WorldHandle, (uint)sections, GCHandle.ToIntPtr(handle), &Receive);
            if (status != 0 || frame.Error is not null) throw new InvalidOperationException($"typed graphics observation failed ({status})", frame.Error);
            return frame;
        }
        finally { handle.Free(); }
    }

    [UnmanagedCallersOnly(CallConvs = [typeof(CallConvCdecl)])]
    private static int Receive(nint context, uint kind, void* row)
    {
        Frame? frame = null;
        try
        {
            frame = (Frame)GCHandle.FromIntPtr(context).Target!;
            switch (kind)
            {
                case 100: frame.Globals.Add(((Property*)row)->Value); break;
                case 101: frame.Materials.Add(*(ulong*)row, new(StringComparer.Ordinal)); break;
                case 102:
                    var binding = *(MaterialBinding*)row;
                    frame.Materials[binding.Material].Add(Text(binding.Name), binding.Buffer);
                    break;
                case 103:
                    var buffer = *(Buffer*)row;
                    frame.Buffers.Add(buffer.Id, buffer.Contents.Copy());
                    break;
                case 104: frame.Work[^1].RendererLayers = ((View<uint>*)row)->Copy(); break;
                case 105:
                    var property = *(Property*)row;
                    frame.Work[^1].Properties.Add((property.Value, Text(property.GlobalName), property.Resource.Kind));
                    break;
                default: frame.Work.Add(Project(kind, row)); break;
            }
            return 0;
        }
        catch (Exception error)
        {
            if (frame is not null) frame.Error ??= error;
            return 1;
        }
    }

    internal static ManagedWork[] Work(ulong world) => Observe(Sections.Work, world).Work.ToArray();

    // Existing command assertions use these diagnostic descriptions. They are formatted here
    // from typed variants and properties, with no native text transport or parsing.
    internal static string[] Take() => Describe(Work(DisunityHost.WorldHandle));

    internal static string[] Describe(ManagedWork[] work) => work.Select(Describe).ToArray();

    private static readonly int MarkerId = Shader.PropertyToID("_CommandWireReaderMarker");

    internal static void AppendMarker()
    {
        using var marker = new CommandBuffer();
        marker.ReleaseTemporaryRT(MarkerId);
        Graphics.ExecuteCommandBuffer(marker);
    }

    internal static string[] TakeOrdered()
    {
        AppendMarker();
        var records = Work(DisunityHost.WorldHandle);
        if (records.Length == 0 || records[^1].Tag != 9 || records[^1].NameId != MarkerId)
            throw new InvalidOperationException("the terminal marker is missing from the ordered work");
        return Describe(records[..^1]);
    }

    internal static bool IsMarker(ManagedWork work) => work.Tag == 9 && work.NameId == MarkerId;
    private static string Text(View<byte> text) => Encoding.UTF8.GetString(text.Span);
}

internal sealed class ManagedWork
{
    public uint Tag { get; init; }
    public string Line { get; init; } = "";
    public string Camera { get; init; } = "";
    public uint SourceKind { get; init; }
    public ulong Source { get; init; }
    public uint TargetKind { get; init; }
    public ulong Target { get; init; }
    public ulong Material { get; init; }
    public int Pass { get; init; }
    public uint SourceElement { get; init; }
    public uint SourceMip { get; init; }
    public uint TargetElement { get; init; }
    public uint TargetMip { get; init; }
    public ulong Shader { get; init; }
    public uint Kernel { get; init; }
    public uint[] Groups { get; init; } = [];
    public List<(ComputeTestSupport.Entry Value, string GlobalName, uint ResourceKind)> Properties { get; } = [];
    public ComputeTestSupport.Entry[] Bindings => Properties.Select(p => p.Value).ToArray();
    public ulong Request { get; init; }
    public uint X { get; init; }
    public uint Y { get; init; }
    public uint Width { get; init; }
    public uint Height { get; init; }
    public uint[]? RendererLayers { get; set; }
    public int NameId { get; init; }
    public bool HasBlock { get; init; }
}
