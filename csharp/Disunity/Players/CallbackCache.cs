using System.Security.Cryptography;

namespace Disunity.Hosting;

/// <summary>
/// Holds the rewritten images of a player's game assemblies (<see cref="PlayerCallbackRewriter"/>) on disk, so the
/// load context reads a real file with the assembly's own file name, which games that copy assemblies by
/// <c>Assembly.Location</c> need. An image is stored as
/// <c>&lt;directory&gt;/r&lt;revision&gt;/&lt;sha256 of the original, hex&gt;/&lt;file name&gt;</c>, next to the original's symbol
/// file when it has one, and a stored image is reused for an identical original under the same <see cref="Revision"/>.
/// </summary>
internal sealed class CallbackCache(string directory, Action<string>? log)
{
    /// <summary>The revision of what the rewrite produces. Images stored under another revision are not reused, so any change
    /// to the rewrite's output (a new kind of edit, like the job registration access grant of revision 2) must raise it.</summary>
    internal const int Revision = 3;

    /// <summary>
    /// The file to load for the game assembly at <paramref name="path"/>: the cached rewritten image, written now if
    /// the cache lacks it, or <paramref name="path"/> itself when the assembly has nothing to rewrite.
    /// </summary>
    public string Resolve(string name, string path)
    {
        var original = File.ReadAllBytes(path);
        var folder = Path.Combine(directory, "r" + Revision, Convert.ToHexString(SHA256.HashData(original)).ToLowerInvariant());
        var cached = Path.Combine(folder, Path.GetFileName(path));
        if (File.Exists(cached))
        {
            log?.Invoke($"native callbacks kept: {name} (cached)");
            return cached;
        }
        var rewrite = PlayerCallbackRewriter.Rewrite(original, Path.GetDirectoryName(path));
        if (rewrite.Failure is not null) log?.Invoke(FailureLine(name, rewrite));
        if (rewrite.Image is null) return path;
        Directory.CreateDirectory(folder);
        CopySymbols(path, folder);
        Publish(cached, rewrite.Image);
        if (rewrite.Sites > 0) log?.Invoke($"native callbacks kept: {name} ({rewrite.Sites} sites)");
        if (rewrite.CompressionReadSites > 0) log?.Invoke($"compression reads fill: {name} ({rewrite.CompressionReadSites} sites)");
        if (rewrite.SelfAccess) log?.Invoke($"ignores access checks to itself: {name}");
        return cached;
    }

    private static string FailureLine(string name, CallbackRewrite rewrite) => rewrite.Sites > 0
        ? $"native callbacks not kept: {name} ({rewrite.Sites} sites): {rewrite.Failure}"
        : $"ignores access checks to itself not added: {name}: {rewrite.Failure}";

    private static void CopySymbols(string path, string folder)
    {
        var symbols = Path.ChangeExtension(path, ".pdb");
        if (File.Exists(symbols)) File.Copy(symbols, Path.Combine(folder, Path.GetFileName(symbols)), overwrite: true);
    }

    /// <summary>
    /// Writes the image beside its final name and moves it into place, so a file that exists is complete, even when
    /// two hosts fill the cache at once.
    /// </summary>
    private static void Publish(string cached, byte[] image)
    {
        var temporary = $"{cached}.{Guid.NewGuid():N}.tmp";
        File.WriteAllBytes(temporary, image);
        try
        {
            File.Move(temporary, cached);
        }
        catch (IOException) when (File.Exists(cached))
        {
            File.Delete(temporary);
        }
    }
}
