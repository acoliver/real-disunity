using System.IO.Compression;
using Mono.Cecil;
using Mono.Cecil.Cil;

/// <summary>Player IL with explicit Read member references, including ones a C# compiler can canonicalize to Stream.</summary>
internal static class CompressionReadAssembly
{
    public const string AssemblyName = "CompressionPlayer";
    internal static readonly Type Formatter = Type.GetType(
        "System.Runtime.Serialization.Formatters.Binary.BinaryFormatter, System.Runtime.Serialization.Formatters", throwOnError: true)!;

    public static byte[] Build()
    {
        using var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition(AssemblyName, new Version(1, 0)), AssemblyName, ModuleKind.Dll);
        var module = assembly.MainModule;
        var player = new TypeDefinition("Game", "Reads", TypeAttributes.Public, module.ImportReference(typeof(object)));
        module.Types.Add(player);
        AddRead(player, "Gzip", typeof(GZipStream));
        AddRead(player, "Stream", typeof(Stream));
        AddRead(player, "Deflate", typeof(DeflateStream));
        AddRead(player, "Span", typeof(GZipStream), span: true);
        AddRead(player, "Zlib", typeof(ZLibStream));
        AddRead(player, "DirectGzip", typeof(GZipStream), direct: true);
        AddRead(player, "DirectMemory", typeof(MemoryStream), direct: true);
        AddDerivedRead(player);
        AddReplay(player);
        return Write(assembly);
    }

    public static byte[] BuildUnresolvable()
    {
        using var assembly = AssemblyDefinition.CreateAssembly(new AssemblyNameDefinition(AssemblyName, new Version(1, 0)), AssemblyName, ModuleKind.Dll);
        var module = assembly.MainModule;
        var player = new TypeDefinition("Game", "Reads", TypeAttributes.Public, module.ImportReference(typeof(object)));
        module.Types.Add(player);
        var dependency = new AssemblyNameReference("MissingReadDependency", new Version(1, 0));
        module.AssemblyReferences.Add(dependency);
        var external = new TypeReference("Dependency", "Input", module, dependency);
        AddArrayRead(player, "UnresolvableRead", external);
        return Write(assembly);
    }

    private static byte[] Write(AssemblyDefinition assembly)
    {
        using var image = new MemoryStream();
        assembly.Write(image);
        return image.ToArray();
    }

    private static void AddDerivedRead(TypeDefinition player)
    {
        var module = player.Module;
        var derived = new TypeDefinition("Game", "DerivedGzip", TypeAttributes.Public, module.ImportReference(typeof(GZipStream)));
        module.Types.Add(derived);
        var constructor = new MethodDefinition(".ctor", MethodAttributes.Public | MethodAttributes.SpecialName | MethodAttributes.RTSpecialName,
            module.TypeSystem.Void);
        constructor.Parameters.Add(new ParameterDefinition(module.ImportReference(typeof(Stream))));
        var il = constructor.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Ldc_I4_0); // CompressionMode.Decompress
        il.Emit(OpCodes.Call, module.ImportReference(typeof(GZipStream).GetConstructor([typeof(Stream), typeof(CompressionMode)])));
        il.Emit(OpCodes.Ret);
        derived.Methods.Add(constructor);
        AddArrayRead(player, "DerivedGzip", derived);
    }

    private static void AddArrayRead(TypeDefinition player, string name, TypeReference owner)
    {
        var module = player.Module;
        var bytes = new ArrayType(module.TypeSystem.Byte);
        var read = new MethodReference("Read", module.TypeSystem.Int32, owner) { HasThis = true };
        var method = new MethodDefinition(name, MethodAttributes.Public | MethodAttributes.Static, module.TypeSystem.Int32);
        method.Parameters.Add(new ParameterDefinition(owner));
        foreach (var type in new TypeReference[] { bytes, module.TypeSystem.Int32, module.TypeSystem.Int32 })
        {
            read.Parameters.Add(new ParameterDefinition(type));
            method.Parameters.Add(new ParameterDefinition(type));
        }
        var il = method.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Ldarg_2);
        il.Emit(OpCodes.Ldarg_3);
        il.Emit(OpCodes.Callvirt, read);
        il.Emit(OpCodes.Ret);
        player.Methods.Add(method);
    }

    private static void AddRead(TypeDefinition player, string name, Type owner, bool span = false, bool direct = false)
    {
        var module = player.Module;
        var method = AddMethod(player, name, typeof(int), owner, typeof(byte[]), typeof(int), typeof(int));
        var il = method.Body.GetILProcessor();
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Ldarg_2);
        il.Emit(OpCodes.Ldarg_3);
        var parameters = span ? new[] { typeof(Span<byte>) } : new[] { typeof(byte[]), typeof(int), typeof(int) };
        if (span)
            il.Emit(OpCodes.Newobj, module.ImportReference(typeof(Span<byte>).GetConstructor([typeof(byte[]), typeof(int), typeof(int)])));
        il.Emit(direct ? OpCodes.Call : OpCodes.Callvirt, module.ImportReference(owner.GetMethod("Read", parameters)));
        il.Emit(OpCodes.Ret);
    }

    // One gzip Read into the full-size buffer. Ignore its return value and deserialize the concatenated streams.
    private static void AddReplay(TypeDefinition player)
    {
        var module = player.Module;
        var method = AddMethod(player, "Replay", typeof(object[]), typeof(GZipStream), typeof(int), typeof(int));
        var il = method.Body.GetILProcessor();
        var buffer = Local(method, typeof(byte[]));
        var memory = Local(method, typeof(MemoryStream));
        var formatter = Local(method, Formatter);
        var result = Local(method, typeof(object[]));
        var index = Local(method, typeof(int));
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Newarr, module.TypeSystem.Byte);
        il.Emit(OpCodes.Stloc, buffer);
        il.Emit(OpCodes.Ldarg_0);
        il.Emit(OpCodes.Ldloc, buffer);
        il.Emit(OpCodes.Ldc_I4_0);
        il.Emit(OpCodes.Ldarg_1);
        il.Emit(OpCodes.Callvirt, module.ImportReference(typeof(GZipStream).GetMethod("Read", [typeof(byte[]), typeof(int), typeof(int)])));
        il.Emit(OpCodes.Pop);
        il.Emit(OpCodes.Ldloc, buffer);
        il.Emit(OpCodes.Newobj, module.ImportReference(typeof(MemoryStream).GetConstructor([typeof(byte[])])));
        il.Emit(OpCodes.Stloc, memory);
        il.Emit(OpCodes.Newobj, module.ImportReference(Formatter.GetConstructor(Type.EmptyTypes)));
        il.Emit(OpCodes.Stloc, formatter);
        il.Emit(OpCodes.Ldarg_2);
        il.Emit(OpCodes.Newarr, module.TypeSystem.Object);
        il.Emit(OpCodes.Stloc, result);
        var condition = il.Create(OpCodes.Ldloc, index);
        var loop = il.Create(OpCodes.Ldloc, result);
        il.Emit(OpCodes.Br_S, condition);
        il.Append(loop);
        il.Emit(OpCodes.Ldloc, index);
        il.Emit(OpCodes.Ldloc, formatter);
        il.Emit(OpCodes.Ldloc, memory);
        il.Emit(OpCodes.Callvirt, module.ImportReference(Formatter.GetMethod("Deserialize", [typeof(Stream)])));
        il.Emit(OpCodes.Stelem_Ref);
        il.Emit(OpCodes.Ldloc, index);
        il.Emit(OpCodes.Ldc_I4_1);
        il.Emit(OpCodes.Add);
        il.Emit(OpCodes.Stloc, index);
        il.Append(condition);
        il.Emit(OpCodes.Ldarg_2);
        il.Emit(OpCodes.Blt_S, loop);
        il.Emit(OpCodes.Ldloc, result);
        il.Emit(OpCodes.Ret);
    }

    private static MethodDefinition AddMethod(TypeDefinition player, string name, Type result, params Type[] arguments)
    {
        var module = player.Module;
        var method = new MethodDefinition(name, MethodAttributes.Public | MethodAttributes.Static, module.ImportReference(result));
        foreach (var type in arguments) method.Parameters.Add(new ParameterDefinition(module.ImportReference(type)));
        player.Methods.Add(method);
        return method;
    }

    private static VariableDefinition Local(MethodDefinition method, Type type)
    {
        method.Body.InitLocals = true;
        var local = new VariableDefinition(method.Module.ImportReference(type));
        method.Body.Variables.Add(local);
        return local;
    }
}
