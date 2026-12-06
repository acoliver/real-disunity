using Mono.Cecil;
using Mono.Cecil.Cil;

namespace Disunity.Hosting;

/// <summary>Redirects synchronous Stream.Read calls in player IL to <see cref="CompressionReads"/>.</summary>
internal static class CompressionReadRewriter
{
    internal sealed record Site(MethodDefinition Caller, Instruction Instruction, MethodReference Target);

    public static List<Site> FindSites(ModuleDefinition module)
    {
        var sites = new List<Site>();
        // Most references are to the same few types. Traverse each hierarchy only once per module.
        var streamTypes = new Dictionary<TypeReference, bool>();
        foreach (var caller in module.GetTypes().SelectMany(t => t.Methods).Where(m => m.HasBody))
        foreach (var instruction in caller.Body.Instructions)
        {
            if (!IsRead(instruction) || instruction.Operand is not MethodReference target) continue;
            var site = new Site(caller, instruction, target);
            if (IsStream(site, streamTypes)) sites.Add(site);
        }
        return sites;
    }

    public static void ReplaceSites(List<Site> sites)
    {
        for (int i = 0; i < sites.Count; i++)
        {
            var site = sites[i];
            try
            {
                var prefix = site.Instruction.Previous;
                if (prefix?.OpCode.OpCodeType == OpCodeType.Prefix && prefix.OpCode != OpCodes.Tail)
                    throw new NotSupportedException($"unsupported {prefix.OpCode} prefix");
                var target = site.Instruction.OpCode == OpCodes.Callvirt && IsFrameworkReadOwner(site.Target.DeclaringType)
                    ? ImportHelper(site, bindTarget: false)
                    : BindOriginalTarget(site, i);
                site.Instruction.OpCode = OpCodes.Call;
                site.Instruction.Operand = target;
            }
            catch (Exception error)
            {
                throw Failure(site, error);
            }
        }
    }

    internal static InvalidOperationException Failure(Site site, Exception error) => new(
        $"compression Read rewrite failed in {site.Caller.Module.Assembly.Name.Name}, {site.Caller.FullName}, " +
        $"IL_{site.Instruction.Offset:x4} ({site.Target.FullName}): {error.Message}", error);

    private static bool IsRead(Instruction instruction) =>
        (instruction.OpCode == OpCodes.Call || instruction.OpCode == OpCodes.Callvirt)
        && instruction.Operand is MethodReference { Name: "Read", HasThis: true, HasGenericParameters: false, ReturnType.MetadataType: MetadataType.Int32 } read
        && (read.Parameters is [{ ParameterType.FullName: "System.Span`1<System.Byte>" }]
            || read.Parameters is [{ ParameterType.FullName: "System.Byte[]" }, { ParameterType.MetadataType: MetadataType.Int32 },
                { ParameterType.MetadataType: MetadataType.Int32 }]);

    private static bool IsStream(Site site, Dictionary<TypeReference, bool> streamTypes)
    {
        var owner = site.Target.DeclaringType;
        if (streamTypes.TryGetValue(owner, out bool result)) return result;
        try { return streamTypes[owner] = DescendsFromStream(owner); }
        catch (Exception error) { throw Failure(site, error); }
    }

    private static bool DescendsFromStream(TypeReference owner)
    {
        for (TypeReference? type = owner; type is not null;)
        {
            if (IsFrameworkReadOwner(type)) return true;
            if (type.MetadataType == MetadataType.Object || type.IsValueType) return false;
            var definition = type.Resolve() ?? throw new ResolutionException(type);
            type = definition.BaseType;
        }
        return false;
    }

    // Framework member references may use Mono's mscorlib or System rather than the CoreCLR declaring assembly.
    private static bool IsFrameworkReadOwner(TypeReference type) =>
        type.FullName is "System.IO.Stream" or "System.IO.Compression.GZipStream" or "System.IO.Compression.DeflateStream" or "System.IO.Compression.ZLibStream"
        && (type.Scope is ModuleDefinition module ? module.Assembly.Name.Name : type.Scope.Name) is "mscorlib" or "System" or "System.Runtime" or "System.IO" or "netstandard" or "System.Private.CoreLib" or "System.IO.Compression";

    private static MethodReference ImportHelper(Site site, bool bindTarget)
    {
        Type[] parameters = site.Target.Parameters.Count == 1 ? [typeof(Stream), typeof(Span<byte>)] :
            [typeof(Stream), typeof(byte[]), typeof(int), typeof(int)];
        if (bindTarget) parameters = [..parameters, ReaderType(site)];
        var name = bindTarget ? nameof(CompressionReads.ReadWithTarget) : nameof(CompressionReads.Read);
        return site.Caller.Module.ImportReference(typeof(CompressionReads).GetMethod(name, parameters)!);
    }

    private static Type ReaderType(Site site) => site.Target.Parameters.Count == 1
        ? typeof(CompressionReads.SpanRead) : typeof(CompressionReads.ArrayRead);

    // Keep explicit calls nonvirtual and respect Read methods on subclasses that hide (rather than override) Stream.Read.
    // The thunk lives with the caller to retain its access to the original method. The call site keeps its stack shape.
    private static MethodReference BindOriginalTarget(Site site, int index)
    {
        var owner = site.Caller.DeclaringType;
        if (owner.HasGenericParameters || site.Target.DeclaringType.ContainsGenericParameter)
            throw new NotSupportedException("cannot bind a Read target in a generic context");
        var module = owner.Module;
        var name = $"<DisunityCompressionRead>{index}";
        while (owner.Methods.Any(m => m.Name == name)) name += "_";
        var thunk = new MethodDefinition(name, MethodAttributes.Static | MethodAttributes.Private, module.TypeSystem.Int32);
        thunk.Parameters.Add(new ParameterDefinition(site.Target.DeclaringType));
        foreach (var parameter in site.Target.Parameters)
            thunk.Parameters.Add(new ParameterDefinition(parameter.ParameterType));
        owner.Methods.Add(thunk);

        var il = thunk.Body.GetILProcessor();
        foreach (var parameter in thunk.Parameters) il.Emit(OpCodes.Ldarg, parameter);
        il.Emit(OpCodes.Ldarg_0);
        if (site.Instruction.OpCode == OpCodes.Callvirt)
        {
            il.Emit(OpCodes.Dup);
            il.Emit(OpCodes.Ldvirtftn, site.Target);
        }
        else il.Emit(OpCodes.Ldftn, site.Target);
        il.Emit(OpCodes.Newobj, module.ImportReference(ReaderType(site).GetConstructor([typeof(object), typeof(IntPtr)])));
        il.Emit(OpCodes.Call, ImportHelper(site, bindTarget: true));
        il.Emit(OpCodes.Ret);
        return thunk;
    }
}
