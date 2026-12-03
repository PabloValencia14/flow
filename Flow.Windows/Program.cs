using System.IO;
using System.Security.Cryptography;
using System.Text;
using System.Windows;

namespace Flow.Windows;

public partial class App : System.Windows.Application
{
    public App()
    {
        Resources.MergedDictionaries.Add(new ResourceDictionary
        {
            Source = new Uri("FlowStyles.xaml", UriKind.RelativeOrAbsolute)
        });
        ThemeManager.ApplyTheme(AppTheme.Dark);
    }
}

public static class Program
{
    [STAThread]
    public static void Main(string[] args)
    {
        var profile = Path.TrimEndingDirectorySeparator(Path.GetFullPath(LocalOutbox.DataRoot)).ToUpperInvariant();
        var name = @"Local\Flow.Windows." + Convert.ToHexString(SHA256.HashData(Encoding.UTF8.GetBytes(profile)));
        using var showPanel = new EventWaitHandle(false, EventResetMode.AutoReset, name + ".Show");
        using var instance = new Mutex(false, name, out var firstInstance);
        if (!firstInstance)
        {
            if (!StartsInBackground(args)) showPanel.Set();
            return;
        }

        var app = new App();
        var window = new MainWindow();
        var activation = ThreadPool.RegisterWaitForSingleObject(
            showPanel, (_, _) => window.OpenPanelFromTray(), null, Timeout.Infinite, executeOnlyOnce: false);
        try { app.Run(window); }
        finally { activation.Unregister(null); }
    }

    internal static bool StartsInBackground(IEnumerable<string> args) => args.Any(a =>
        a.Equals("--background", StringComparison.OrdinalIgnoreCase) || a.Equals("-b", StringComparison.OrdinalIgnoreCase));
}
