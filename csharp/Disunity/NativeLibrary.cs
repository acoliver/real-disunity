using System.Reflection;
using System.Runtime.InteropServices;

namespace Disunity.Hosting;

/// <summary>
/// Resolves all engine imports to the native image explicitly selected by the host. The image is
/// either a shared library loaded by path, for a process that dotnet hosts, or the process
/// itself, for an executable that links the engine and exports its ABI.
/// </summary>
internal static class NativeLibrary
{
    private static readonly object Gate = new();
    private static string? _path;
    private static bool _resolverSet;

    internal static void Configure(string path)
    {
        ArgumentException.ThrowIfNullOrWhiteSpace(path);
        var fullPath = NormalizePath(path);
        if (!File.Exists(fullPath))
        {
            throw new FileNotFoundException("native engine library not found", fullPath);
        }
        lock (Gate)
        {
            if (_path != null && !string.Equals(_path, fullPath, StringComparison.Ordinal))
            {
                throw new InvalidOperationException(
                    $"the native engine image cannot change in a live process: configured '{_path}', requested '{fullPath}'");
            }
            _path = fullPath;
        }
    }

    /// <summary>The directory of the configured engine library, or null before configuration.</summary>
    internal static string? LibraryDirectory
    {
        get
        {
            lock (Gate) return _path is null ? null : Path.GetDirectoryName(_path);
        }
    }

    internal static void EnsureLoaded()
    {
        lock (Gate)
        {
            if (_path == null)
            {
                throw new InvalidOperationException("configure the native engine library before using managed engine APIs");
            }
            if (!_resolverSet)
            {
                System.Runtime.InteropServices.NativeLibrary.SetDllImportResolver(
                    typeof(NativeLibrary).Assembly, Resolve);
                _resolverSet = true;
            }
        }
    }

    private static nint Resolve(string libraryName, Assembly assembly, DllImportSearchPath? searchPath)
    {
        if (libraryName != "worldrunner_disunity_ffi")
        {
            return 0;
        }
        lock (Gate)
        {
            var path = _path ?? throw new InvalidOperationException("native engine library is not configured");
            // An executable that is the engine exports the ABI itself. The operating system does
            // not load an executable by path (glibc refuses a position-independent one), and a
            // second copy of the engine would hold a second object table, so the imports bind to
            // the main program.
            return IsProcessImage(path)
                ? System.Runtime.InteropServices.NativeLibrary.GetMainProgramHandle()
                : System.Runtime.InteropServices.NativeLibrary.Load(path);
        }
    }

    private static bool IsProcessImage(string path)
    {
        var process = Environment.ProcessPath;
        return process != null
            && string.Equals(NormalizePath(process), NormalizePath(path), StringComparison.Ordinal);
    }

    internal static string MapWindowsPrefix(string path)
    {
        const string prefix = @"\\?\";
        if (!path.StartsWith(prefix, StringComparison.Ordinal))
        {
            return path;
        }

        var extendedPath = path[prefix.Length..];
        if (extendedPath.StartsWith("UNC\\", StringComparison.OrdinalIgnoreCase))
        {
            return @"\\" + extendedPath[4..];
        }

        return extendedPath.Length >= 2 && char.IsAsciiLetter(extendedPath[0]) && extendedPath[1] == ':'
            ? extendedPath
            : path;
    }

    private static string NormalizePath(string path)
    {
        var fullPath = Path.GetFullPath(path);
        return OperatingSystem.IsWindows() ? MapWindowsPrefix(fullPath) : fullPath;
    }
}
