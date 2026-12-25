using Disunity.Hosting;

internal static class NativeLibraryPathTests
{
    [ManagedTest("native-library-path", Library = LibraryUse.None, Prelude = true)]
    internal static void Run()
    {
        Expect.Equal(@"C:\a\b.exe", Disunity.Hosting.NativeLibrary.MapWindowsPrefix(@"\\?\C:\a\b.exe"),
            "extended drive path loses the Windows prefix");
        Expect.Equal(@"\\server\share\b.exe", Disunity.Hosting.NativeLibrary.MapWindowsPrefix(@"\\?\UNC\server\share\b.exe"),
            "extended UNC path becomes a UNC path");
        Expect.Equal(@"C:\a\b.exe", Disunity.Hosting.NativeLibrary.MapWindowsPrefix(@"C:\a\b.exe"),
            "ordinary drive path is unchanged");
        Expect.Equal(@"\\?\relative\b.exe", Disunity.Hosting.NativeLibrary.MapWindowsPrefix(@"\\?\relative\b.exe"),
            "non-drive extended path is unchanged");
        Console.WriteLine("PASS: Windows native image prefix mapping preserves drive and UNC paths");
    }
}
