namespace Flow.Windows;

internal static class DictationCorrectionPrompt
{
    public static string BuildSystemPrompt(DictationCorrectionContext? context)
        => NativeTextRules.Invoke<string>(new
        {
            Operation = "build_system_prompt",
            Context = NativeTextRules.CorrectionContext(context)
        });

    public static string BuildUserPrompt(string transcript)
        => NativeTextRules.Invoke<string>(new
        {
            Operation = "build_user_prompt",
            Transcript = transcript ?? string.Empty
        });
}
