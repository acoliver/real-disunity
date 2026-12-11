using System.Collections;
using System.Collections.Concurrent;
using System.Globalization;
using System.Reflection;
using System.Text;
using System.Text.Json;
using UnityEngine;
using UnityEngine.Events;

namespace Disunity.Hosting;

/// <summary>
/// Sets serialized script fields from a plan as Unity deserializes them. Public and
/// <c>[SerializeField]</c> fields bind; static, readonly and <c>[NonSerialized]</c> fields do not.
/// A field the data omits keeps its initializer, data for a field the script no longer declares
/// is ignored, and data for a field whose type cannot be loaded fails with the field named and the
/// innermost cause. A nested serializable class is built by <see cref="SerializableInstance"/>. A
/// reference to an <see cref="UnbuiltComponent"/> binds null and reports a difference, when the
/// binder has somewhere to report it. A <c>[SerializeReference]</c> value, which the plan writes as
/// <c>{"$managed": {"class", "assembly", "fields"}}</c>, is built as the class it names, found with
/// <paramref name="assemblies"/>.
/// </summary>
internal sealed class FieldBinder(Func<JsonProperty, Type, object> resolve, Action<string>? difference = null, Func<string, Assembly>? assemblies = null)
{
    private static readonly ConcurrentDictionary<Type, Conversion> Conversions = new();

    /// <summary>Sets the fields, then calls <see cref="ISerializationCallbackReceiver.OnAfterDeserialize"/>
    /// as Unity does once an object's data is loaded.</summary>
    public void Bind(object target, JsonElement fields, string where) =>
        Bind(target, fields, new BindingPath(where, new(4)));

    private void Bind(object target, JsonElement fields, BindingPath path)
    {
        foreach (var field in DisunityHost.SerializedFields(target.GetType()))
            if (fields.TryGetProperty(field.Name, out var value))
                field.SetValue(target, Value(value, field.FieldType, path.Field(field.Name)));
        (target as ISerializationCallbackReceiver)?.OnAfterDeserialize();
    }

    private object? Value(JsonElement value, Type type, BindingPath path)
    {
        try { return Convert(value, type, path); }
        catch (Exception error) when (error is not SceneLoadException)
        {
            throw new SceneLoadException($"{path}: cannot read {value} as {type.Name}: {Cause(error)}", error);
        }
    }

    /// <summary>The innermost exception, which is the failure itself; reflection and type
    /// initialization wrap it in exceptions that say nothing about the cause.</summary>
    private static string Cause(Exception error)
    {
        while (error.InnerException is { } inner) error = inner;
        return $"{error.GetType().Name}: {error.Message}";
    }

    private object? Convert(JsonElement value, Type type, BindingPath path)
    {
        if (value.ValueKind == JsonValueKind.Null && !type.IsValueType) return null;
        if (AsReference(value) is { } reference)
            return reference.NameEquals("$managed"u8) ? Managed(reference.Value, type, path) : Reference(reference, type, path);

        var conversion = Conversions.GetOrAdd(type, static type => Classify(type));
        return conversion.Kind switch
        {
            Kind.String => value.GetString(),
            Kind.Boolean => Text(value) switch { "0" => false, "1" => true, var other => throw new FormatException(other) },
            Kind.Enum => Enum.ToObject(type, long.Parse(Text(value), CultureInfo.InvariantCulture)),
            Kind.Float => float.Parse(Text(value), NumberStyles.Float, CultureInfo.InvariantCulture),
            Kind.Double => double.Parse(Text(value), NumberStyles.Float, CultureInfo.InvariantCulture),
            Kind.ULong => ulong.Parse(Text(value), CultureInfo.InvariantCulture),
            // Convert the parsed long directly, with the same overflow error as ChangeType.
            Kind.Int => System.Convert.ToInt32(long.Parse(Text(value), CultureInfo.InvariantCulture)),
            Kind.Primitive => System.Convert.ChangeType(long.Parse(Text(value), CultureInfo.InvariantCulture), type, CultureInfo.InvariantCulture),
            Kind.Builtin => conversion.Read!(value),
            Kind.Array => Array(value, conversion.Element!, path),
            Kind.List => List(value, type, conversion.Element!, path),
            Kind.Event => Event(value, type, path),
            Kind.Serialized => Nested(value, type, path),
            _ => throw new SceneLoadException($"{path}: {type} fields cannot be loaded"),
        };
    }

    private enum Kind { Unsupported, String, Boolean, Enum, Float, Double, ULong, Int, Primitive, Builtin, Array, List, Event, Serialized }
    private readonly record struct Conversion(Kind Kind, Type? Element = null, Func<JsonElement, object>? Read = null);

    private static Conversion Classify(Type type)
    {
        if (type == typeof(string)) return new(Kind.String);
        if (type == typeof(bool)) return new(Kind.Boolean);
        if (type.IsEnum) return new(Kind.Enum);
        if (type == typeof(float)) return new(Kind.Float);
        if (type == typeof(double)) return new(Kind.Double);
        // A ulong may exceed long's range.
        if (type == typeof(ulong)) return new(Kind.ULong);
        if (type.IsPrimitive) return new(type == typeof(int) ? Kind.Int : Kind.Primitive);
        if (ValueReader.ReaderFor(type) is { } read) return new(Kind.Builtin, Read: read);
        if (type.IsArray) return new(Kind.Array, type.GetElementType()!);
        if (type.IsGenericType && type.GetGenericTypeDefinition() == typeof(List<>)) return new(Kind.List, type.GetGenericArguments()[0]);
        if (typeof(IPersistentCalls).IsAssignableFrom(type)) return new(Kind.Event);
        return new(SerializableInstance.IsSerializedClass(type) ? Kind.Serialized : Kind.Unsupported);
    }

    private object Nested(JsonElement value, Type type, BindingPath path)
    {
        var nested = SerializableInstance.Create(type);
        Bind(nested, value, path);
        return nested;
    }

    /// <summary>The reference a value is, when it is a one-member object such as <c>{"$object": 3}</c>.</summary>
    private static JsonProperty? AsReference(JsonElement value)
    {
        if (value.ValueKind != JsonValueKind.Object) return null;
        var members = value.EnumerateObject();
        if (!members.MoveNext()) return null;
        var only = members.Current;
        return !members.MoveNext() && only.Name.StartsWith('$') ? only : null;
    }

    /// <summary>A <c>[SerializeReference]</c> value: an instance of the class the plan names, which must be
    /// assignable to the field's declared type, with its fields bound.</summary>
    private object Managed(JsonElement value, Type declared, BindingPath path)
    {
        var (assembly, name) = (Text(value.GetProperty("assembly")), Text(value.GetProperty("class")));
        var resolver = assemblies
            ?? throw new SceneLoadException($"{path}: the plan holds a {name} value for a [SerializeReference] field, and the loader has no assembly resolver");
        var type = resolver(assembly).GetType(name.Replace('/', '+'), throwOnError: false)
            ?? throw new SceneLoadException($"{path}: {assembly} has no class {name}");
        if (!declared.IsAssignableFrom(type) || type.IsAbstract || type.IsInterface || typeof(UnityEngine.Object).IsAssignableFrom(type))
            throw new SceneLoadException($"{path}: a {declared.Name} field cannot hold a {name}");
        var instance = SerializableInstance.Create(type);
        Bind(instance, value.GetProperty("fields"), path);
        return instance;
    }

    private static string Text(JsonElement value) => value.GetString() ?? throw new FormatException("expected a value");

    private object? Reference(JsonProperty reference, Type type, BindingPath path)
    {
        var target = resolve(reference, type);
        if (target is UnbuiltComponent unbuilt && difference is not null)
        {
            if (!unbuilt.CanBeHeldBy(type))
                throw new SceneLoadException($"{path}: a {type.Name} field references a {unbuilt.Class}");
            difference($"{path}: references a {unbuilt.Class} component, which is not built yet");
            return null;
        }
        if (!type.IsInstanceOfType(target))
            throw new SceneLoadException($"{path}: a {type.Name} field references a {target.GetType().Name}");
        return target;
    }

    private System.Array Array(JsonElement value, Type element, BindingPath path)
    {
        var array = System.Array.CreateInstance(element, value.GetArrayLength());
        var i = 0;
        foreach (var item in value.EnumerateArray())
        {
            array.SetValue(Value(item, element, path.Index(i)), i);
            i++;
        }
        return array;
    }

    private IList List(JsonElement value, Type type, Type element, BindingPath path)
    {
        var list = (IList)Activator.CreateInstance(type, value.GetArrayLength())!;
        var i = 0;
        foreach (var item in value.EnumerateArray()) list.Add(Value(item, element, path.Index(i++)));
        return list;
    }

    /// <summary>A UnityEvent with its authored calls. Each call's method is checked now, so a
    /// renamed method fails the load instead of the event.</summary>
    private object Event(JsonElement value, Type type, BindingPath path)
    {
        var target = (IPersistentCalls)Activator.CreateInstance(type, nonPublic: true)!;
        var calls = value.GetProperty("m_PersistentCalls").GetProperty("m_Calls");
        var i = 0;
        foreach (var call in calls.EnumerateArray())
        {
            var arguments = call.GetProperty("m_Arguments");
            var at = path.Call(i++);
            var persistent = new PersistentCall
            {
                Target = (UnityEngine.Object?)Value(call.GetProperty("m_Target"), typeof(UnityEngine.Object), at),
                MethodName = Text(call.GetProperty("m_MethodName")),
                Mode = (PersistentListenerMode)int.Parse(Text(call.GetProperty("m_Mode")), CultureInfo.InvariantCulture),
                CallState = (UnityEventCallState)int.Parse(Text(call.GetProperty("m_CallState")), CultureInfo.InvariantCulture),
                ObjectArgument = (UnityEngine.Object?)Value(arguments.GetProperty("m_ObjectArgument"), typeof(UnityEngine.Object), at),
                IntArgument = (int)Value(arguments.GetProperty("m_IntArgument"), typeof(int), at)!,
                FloatArgument = (float)Value(arguments.GetProperty("m_FloatArgument"), typeof(float), at)!,
                StringArgument = Text(arguments.GetProperty("m_StringArgument")),
                BoolArgument = (bool)Value(arguments.GetProperty("m_BoolArgument"), typeof(bool), at)!,
            };
            try { target.AddPersistentCall(persistent); }
            catch (Exception error) { throw new SceneLoadException($"{at}: {error.Message}", error); }
        }
        return target;
    }

    private readonly record struct PathPart(string Prefix, string? Field, int Index);

    // Each root bind owns one buffer. A path's depth keeps its prefix intact while children reuse the tail.
    private readonly struct BindingPath(string root, List<PathPart> parts, int depth = 0)
    {
        public BindingPath Field(string name) => Append(new(".", name, 0));
        public BindingPath Index(int index) => Append(new("[", null, index));
        public BindingPath Call(int index) => Append(new(" call ", null, index));

        private BindingPath Append(PathPart part)
        {
            if (depth == parts.Count) parts.Add(part);
            else parts[depth] = part;
            return new(root, parts, depth + 1);
        }

        public override string ToString()
        {
            var text = new StringBuilder(root);
            for (var i = 0; i < depth; i++)
            {
                var part = parts[i];
                text.Append(part.Prefix);
                if (part.Field is { } field) text.Append(field);
                else text.Append(part.Index);
                if (part.Prefix == "[") text.Append(']');
            }
            return text.ToString();
        }
    }
}
