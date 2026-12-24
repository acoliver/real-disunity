using System.Xml;
using System.Xml.Linq;

namespace Disunity.Hosting;

/// <summary>
/// A macOS plugin bundle that is a directory: its <c>Contents/Info.plist</c> names, with
/// <c>CFBundleExecutable</c>, the library file under <c>Contents/MacOS</c>.
/// </summary>
internal static class PluginBundle
{
    private static readonly char[] Separators = { '/', '\\' };

    /// <summary>The library file of the bundle directory <paramref name="bundle"/>, which serves the import <paramref name="plugin"/>.</summary>
    /// <exception cref="DllNotFoundException">The bundle does not name a library file it holds.</exception>
    public static string Executable(string plugin, string bundle)
    {
        var plist = Path.Combine(bundle, "Contents", "Info.plist");
        if (!File.Exists(plist)) throw Broken(plugin, bundle, "it has no Contents/Info.plist");
        var executable = ExecutableName(Read(plugin, bundle, plist))
            ?? throw Broken(plugin, bundle, "its Contents/Info.plist has no CFBundleExecutable string");
        if (executable.IndexOfAny(Separators) >= 0 || executable.Contains("..", StringComparison.Ordinal))
            throw Broken(plugin, bundle, $"its CFBundleExecutable '{executable}' is not a file name");
        var path = Path.Combine(bundle, "Contents", "MacOS", executable);
        return File.Exists(path) ? path : throw Broken(plugin, bundle, $"its executable {path} does not exist");
    }

    private static XDocument Read(string plugin, string bundle, string plist)
    {
        // A plist's DOCTYPE names a DTD on the network, which reading the file must not fetch.
        var settings = new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore, XmlResolver = null };
        try
        {
            using var stream = File.OpenRead(plist);
            using var reader = XmlReader.Create(stream, settings);
            return XDocument.Load(reader);
        }
        catch (Exception error) when (error is XmlException or IOException or UnauthorizedAccessException)
        {
            throw Broken(plugin, bundle, $"its Contents/Info.plist cannot be read: {error.Message}", error);
        }
    }

    /// <summary>The string that follows the <c>CFBundleExecutable</c> key of the top-level dictionary, or null.</summary>
    private static string? ExecutableName(XDocument plist)
    {
        var key = plist.Root?.Element("dict")?.Elements("key").FirstOrDefault(entry => entry.Value == "CFBundleExecutable");
        var value = key?.ElementsAfterSelf().FirstOrDefault();
        return value is not null && value.Name == "string" && value.Value.Length > 0 ? value.Value : null;
    }

    private static DllNotFoundException Broken(string plugin, string bundle, string cause, Exception? inner = null) =>
        new($"native plugin {plugin}: bundle {bundle} does not load: {cause}", inner);
}
