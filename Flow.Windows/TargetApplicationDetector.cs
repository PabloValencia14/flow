namespace Flow.Windows;

/// <summary>
/// Classifies the foreground destination for the correction profile.
/// The full window title is only passed into the local Rust classifier.
/// </summary>
public static class TargetApplicationDetector
{
    public static string? Detect(string? processName, string? windowTitle)
        => NativeTextRules.Invoke<string?>(new
        {
            Operation = "detect_target",
            ProcessName = processName,
            WindowTitle = windowTitle
        });
}
