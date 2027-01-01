using System.Globalization;
using System.Runtime.CompilerServices;

internal static unsafe partial class GraphicsProbe
{
    private readonly record struct Reference(ulong Id, uint Kind)
    {
        internal uint SourceKind => Kind == 5 ? 0 : Kind;
        internal string Target => Kind switch
        {
            0 => $"Render:{Id}", 1 => $"Temp:{unchecked((int)Id)}", 2 => "Camera", 3 => "None",
            uint.MaxValue => "-", _ => throw new InvalidOperationException($"unknown test target kind {Kind}"),
        };
        internal string BlitTarget => Kind == 1 ? $"temp:{unchecked((int)Id)}" : Id.ToString(CultureInfo.InvariantCulture);
    }
    private readonly record struct Camera(uint Slot, uint Generation)
    {
        public override string ToString() => $"{Slot}.{Generation}";
    }
    private readonly record struct CameraRender(Camera Camera, ulong Target);
    private readonly record struct Blit(Reference Source, Reference Target, ulong Material, int Pass);
    private readonly record struct Copy(Reference Source, Reference Target, uint SourceElement, uint SourceMip, uint TargetElement, uint TargetMip);
    private readonly record struct Dispatch(ulong Shader, uint Kernel, UInt3 Groups);
    private readonly record struct Targets(View<Reference> Colors, Reference Depth, uint Mip, int Face, int Slice);
    private readonly record struct Clear(Float4 Value, float Depth, uint Stencil, uint Flags);
    private readonly record struct Keyword(View<byte> Name, uint Enabled);
    private readonly record struct Allocate(int Id, uint Width, uint Height, uint Format, uint Depth, uint Mips, uint Srgb,
        uint Dimension, uint Volume, uint AutoMips, uint WrapU, uint WrapV, uint WrapW, uint Filter, uint Aniso, float Bias);
    [InlineArray(3)] private struct UInt3 { private uint _element; }
    [InlineArray(4)] private struct Float4 { private float _element; }
    [InlineArray(16)] private struct Float16 { private float _element; }
    private readonly record struct Matrices(Float16 View, Float16 Projection);
    private readonly record struct Sky(ulong Mesh, ulong Material, Matrices Matrices, uint HasView, uint HasProjection);
    private readonly record struct Cull(ulong Id, Camera Camera, View<Float4> Planes, uint Mask, uint Options);
    private readonly record struct Setup(Camera Camera, Matrices Matrices, Reference Target, View<ulong> Colors, ulong Depth, uint HasBuffers, uint Bind);
    private readonly record struct ReadPixels(ulong Request, ulong Texture, uint X, uint Y, uint Width, uint Height);
    private readonly record struct DrawList(ulong Id, ulong Cull, View<View<byte>> Tags, ulong Material,
        int QueueMin, int QueueMax, uint Layers, uint RenderingLayers, uint Sorting, uint PerObject, int Pass);
    private readonly record struct ShadowList(ulong Id, ulong Cull, View<Float4> Planes, Float4 Sphere, int Light,
        uint Filter, uint Projection, uint LayerTest, uint LightRenderingLayers);
    private readonly record struct Mesh(ulong MeshId, ulong Material, Float16 Matrix, uint Submesh, int Pass, uint Instances, uint HasBlock);
    private readonly record struct MeshIndirect(ulong MeshId, ulong Material, Float16 Matrix, uint Submesh, int Pass, ulong Args, ulong Offset, uint HasBlock);
    private readonly record struct Procedural(ulong Material, Float16 Matrix, int Pass, uint Topology, uint Vertices, uint Instances);
    private readonly record struct Batch(ulong Mesh, ulong Material, ulong Buffer, ulong Offset, ulong Size, ulong List,
        View<Metadata> Metadata, View<uint> Visible, View<View<byte>> Tags, uint Submesh, int Pass, uint Layer, uint Split, uint Flags);
    private readonly record struct Metadata(View<byte> Name, uint Value);

    private static ManagedWork Project(uint kind, void* row) => kind switch
    {
        0 => CameraWork(*(CameraRender*)row),
        1 => BlitWork(*(Blit*)row),
        2 => CopyWork(*(Copy*)row),
        3 => DispatchWork(*(Dispatch*)row),
        6 => new() { Tag = kind },
        9 => new() { Tag = kind, NameId = *(int*)row, Line = $"Release {*(int*)row}" },
        12 => PixelWork(*(ReadPixels*)row),
        16 => MeshWork(*(Mesh*)row),
        25 => MeshIndirectWork(*(MeshIndirect*)row),
        _ => new() { Tag = kind, Line = Command(kind, row) },
    };

    private static ManagedWork CameraWork(CameraRender row) => new()
    {
        Tag = 0, Camera = row.Camera.ToString(), Target = row.Target,
        Line = $"CameraRender camera={row.Camera} target={row.Target}",
    };

    private static ManagedWork BlitWork(Blit row) => new()
    {
        Tag = 1, SourceKind = row.Source.SourceKind, Source = row.Source.Id, TargetKind = row.Target.Kind,
        Target = row.Target.Id, Material = row.Material, Pass = row.Pass,
        Line = $"Blit source={row.Source.SourceKind}:{row.Source.Id} target={row.Target.BlitTarget} material={row.Material} pass={row.Pass}",
    };

    private static ManagedWork CopyWork(Copy row) => new()
    {
        Tag = 2, SourceKind = row.Source.SourceKind, Source = row.Source.Id, TargetKind = row.Target.Kind, Target = row.Target.Id,
        SourceElement = row.SourceElement, SourceMip = row.SourceMip, TargetElement = row.TargetElement, TargetMip = row.TargetMip,
        Line = $"Copy source={row.Source.SourceKind}:{row.Source.Id}[{row.SourceElement},{row.SourceMip}] target={row.Target.BlitTarget}[{row.TargetElement},{row.TargetMip}]",
    };

    private static ManagedWork DispatchWork(Dispatch row) => new()
    {
        Tag = 3, Shader = row.Shader, Kernel = row.Kernel, Groups = Groups(row.Groups),
    };

    private static ManagedWork PixelWork(ReadPixels row) => new()
    {
        Tag = 12, Request = row.Request, Target = row.Texture, X = row.X, Y = row.Y, Width = row.Width, Height = row.Height,
        Line = $"ReadPixels request={row.Request} texture={row.Texture} rect=({row.X},{row.Y},{row.Width},{row.Height})",
    };

    private static ManagedWork MeshWork(Mesh row) => new()
    {
        Tag = 16, Material = row.Material, HasBlock = row.HasBlock != 0,
        Line = $"DrawMesh mesh={row.MeshId} matrix={Floats(row.Matrix)} material={row.Material} submesh={row.Submesh} pass={row.Pass}"
            + (row.Instances == 1 ? "" : $" instances={row.Instances}"),
    };

    private static ManagedWork MeshIndirectWork(MeshIndirect row) => new()
    {
        Tag = 25, Material = row.Material, HasBlock = row.HasBlock != 0,
        Line = $"DrawMeshIndirect mesh={row.MeshId} matrix={Floats(row.Matrix)} material={row.Material} submesh={row.Submesh} pass={row.Pass} args={row.Args} offset={row.Offset}",
    };

    private static string Command(uint kind, void* row) => kind switch
    {
        4 => DescribeTargets(*(Targets*)row),
        5 => DescribeClear(*(Clear*)row),
        7 => $"Keyword {Text(((Keyword*)row)->Name)}={((Keyword*)row)->Enabled != 0}",
        8 => DescribeAllocation(*(Allocate*)row),
        10 => DescribeCull(*(Cull*)row),
        11 => DescribeSetup(*(Setup*)row),
        13 => DescribeDrawList(*(DrawList*)row),
        14 => $"DrawList list={*(ulong*)row}",
        15 => $"ViewProjection {DescribeMatrices(*(Matrices*)row)}",
        17 => DescribeProcedural(*(Procedural*)row),
        18 => $"Viewport rect={Floats((float*)row, 4)}",
        19 => $"GenerateMips texture={*(ulong*)row}",
        20 => $"Scissor rect={Floats((float*)row, 4)}",
        21 => "ScissorOff",
        22 => $"DepthBias bias={Number(((float*)row)[0])} slope={Number(((float*)row)[1])}",
        23 => DescribeBatch(*(Batch*)row),
        24 => DescribeShadowList(*(ShadowList*)row),
        26 => "DrawUiOverlay",
        27 => DescribeSky(*(Sky*)row),
        _ => throw new InvalidOperationException($"unknown typed work observation {kind}"),
    };

    private static string Describe(ManagedWork work) => work.Tag switch
    {
        3 => $"Dispatch shader={work.Shader} kernel={work.Kernel} groups={string.Join("x", work.Groups)} bindings=[{string.Join(",", work.Bindings.Select(entry => entry.Name))}]",
        6 => $"SetGlobal {DescribeProperty(work.Properties.Single())}",
        16 or 25 => $"{work.Line} block=[{(work.HasBlock ? string.Join(", ", work.Properties.Select(DescribeProperty)) : "-")}]",
        _ => work.Line,
    };

    private static string DescribeTargets(Targets row) =>
        $"SetRenderTarget colors=[{string.Join(",", row.Colors.Copy().Select(color => color.Target))}] depth={row.Depth.Target} mip={row.Mip} face={row.Face} slice={row.Slice}";

    private static string DescribeClear(Clear row) =>
        $"Clear flags={((row.Flags & 1) != 0 ? "C" : "")}{((row.Flags & 2) != 0 ? "D" : "")}{((row.Flags & 4) != 0 ? "S" : "")} color={Floats(row.Value)} depth={row.Depth} stencil={row.Stencil}";

    private static string DescribeAllocation(Allocate row)
    {
        var shape = row.Dimension == 2 && row.Volume == 1 ? "" : $" shape={row.Dimension}x{row.Volume}";
        var auto = row.AutoMips == 0 ? "" : " automips";
        return $"Allocate {row.Id} {row.Width}x{row.Height} format={row.Format} depth={row.Depth} mips={row.Mips} srgb={row.Srgb != 0}{shape}{auto} wrap={row.WrapU}{row.WrapV}{row.WrapW} filter={row.Filter} aniso={row.Aniso} bias={row.Bias}";
    }

    private static string DescribeCull(Cull row) => $"Cull id={row.Id} camera={row.Camera} mask={row.Mask} planes=[{Planes(row.Planes)}] options={row.Options}";
    private static string DescribeMatrices(Matrices row) => $"view={Floats(row.View)} projection={Floats(row.Projection)}";

    private static string DescribeSky(Sky row) =>
        $"DrawSkybox material={row.Material} view={(row.HasView == 0 ? "-" : Floats(row.Matrices.View))} projection={(row.HasProjection == 0 ? "-" : Floats(row.Matrices.Projection))}";

    private static string DescribeSetup(Setup row)
    {
        var buffers = row.HasBuffers == 0 ? "-" : $"[{string.Join(",", row.Colors.Copy())}]/{OptionalId(row.Depth)}";
        return $"SetupCamera bind={row.Bind != 0} camera={row.Camera} {DescribeMatrices(row.Matrices)} target={row.Target.Target} buffers={buffers}";
    }

    private static string DescribeDrawList(DrawList row) =>
        $"CreateList id={row.Id} draw cull={row.Cull} tags=[{Names(row.Tags)}] queue={row.QueueMin}..{row.QueueMax} layers={row.Layers} renderingLayers={row.RenderingLayers} sorting={row.Sorting} perObject={row.PerObject} material={OptionalId(row.Material)} pass={row.Pass}";

    private static string DescribeShadowList(ShadowList row) =>
        $"CreateList id={row.Id} shadow cull={row.Cull} light={row.Light} planes=[{Planes(row.Planes)}] sphere={Floats(row.Sphere)} filter={row.Filter} projection={row.Projection} layerTest={row.LayerTest} lightRenderingLayers={row.LightRenderingLayers}";

    private static string DescribeProcedural(Procedural row) =>
        $"DrawProcedural matrix={Floats(row.Matrix)} material={row.Material} pass={row.Pass} topology={row.Topology} vertices={row.Vertices} instances={row.Instances}";

    private static string DescribeBatch(Batch row) =>
        $"DrawMeshBatch mesh={row.Mesh} material={row.Material} submesh={row.Submesh} pass={row.Pass} buffer={row.Buffer} window={row.Offset}+{row.Size} metadata=[{string.Join(",", row.Metadata.Copy().Select(m => $"{Text(m.Name)}={m.Value}"))}] visible=[{string.Join(",", row.Visible.Copy())}] tags=[{Names(row.Tags)}] layer={row.Layer} split={row.Split} flags={row.Flags}";

    private static string DescribeProperty((ComputeTestSupport.Entry Value, string GlobalName, uint ResourceKind) property)
    {
        var (value, global, kind) = property;
        return $"{value.Name}=" + (value.Kind switch
        {
            0 => $"float {Floats(value.Floats)}", 1 => $"int {value.Int}",
            2 => $"vector {Floats(value.Floats)}", 3 => $"matrix {Floats(value.Floats)}",
            4 => $"texture {DescribeTexture(value, global, kind)}",
            6 => $"vectors {Elements(value.Floats, 4)}", 7 => $"matrices {Elements(value.Floats, 16)}",
            _ => throw new InvalidOperationException($"unknown property kind {value.Kind}"),
        });
    }

    private static string DescribeTexture(ComputeTestSupport.Entry value, string global, uint kind)
    {
        var texture = kind switch
        {
            1 => $"asset:{value.Resource}", 2 => $"render:{value.Resource}", 3 => $"global:{global}",
            4 => $"temporary:{unchecked((int)value.Resource)}", _ => "none",
        };
        return $"{texture} scale={Floats(value.Floats[..2])} offset={Floats(value.Floats[2..])}";
    }

    private static string Planes(View<Float4> planes) => string.Join(",", planes.Copy().Select(plane => Floats(plane)));
    private static string Names(View<View<byte>> names) => string.Join(",", names.Copy().Select(Text));
    private static string OptionalId(ulong id) => id == 0 ? "-" : id.ToString(CultureInfo.InvariantCulture);
    private static string Number(float value) => value.ToString("R", CultureInfo.InvariantCulture);
    private static string Elements(float[] values, int width) => $"[{values.Length / width}] " + string.Join(" ", values.Chunk(width).Select(element => Floats(element)));
    private static uint[] Groups(UInt3 value) => ((ReadOnlySpan<uint>)value).ToArray();
    private static string Floats(Float4 value) => Floats((ReadOnlySpan<float>)value);
    private static string Floats(Float16 value) => Floats((ReadOnlySpan<float>)value);
    private static string Floats(float* ptr, int count) => Floats(new ReadOnlySpan<float>(ptr, count).ToArray());
    private static string Floats(ReadOnlySpan<float> values) => "(" + string.Join(" ", values.ToArray().Select(Number)) + ")";
}
