namespace Flow.Windows;

public static partial class DictationTextProcessor
{
    public static string CleanAsrSegmentText(
        string? rawText,
        double? noSpeechProbability = null,
        double? avgLogProb = null,
        double? compressionRatio = null,
        double? tokenProbability = null)
        => NativeTextRules.Invoke<string>(new
        {
            Operation = "clean_asr_segment_text",
            Text = rawText,
            NoSpeechProbability = JsonMetric(noSpeechProbability),
            AvgLogProb = JsonMetric(avgLogProb),
            CompressionRatio = JsonMetric(compressionRatio),
            TokenProbability = JsonMetric(tokenProbability)
        });

    public static bool NeedsAudioEnergyConfirmation(
        string? text, double? noSpeechProbability = null, double? avgLogProb = null)
        => NativeTextRules.Invoke<bool>(new
        {
            Operation = "needs_audio_energy_confirmation",
            Text = text,
            NoSpeechProbability = JsonMetric(noSpeechProbability),
            AvgLogProb = JsonMetric(avgLogProb)
        });

    public static string RemoveAsrArtifacts(string? text) => CleanAsrSegmentText(text);

    public static string PrepareForCorrection(string text, DictationCorrectionOptions? options = null)
    {
        options ??= new DictationCorrectionOptions();
        return NativeTextRules.Invoke<string>(new
        {
            Operation = "prepare_for_correction",
            Text = text ?? string.Empty,
            options.RemoveFillers,
            options.RemoveRepetitions
        });
    }

    public static string CleanFinal(string text, DictationCorrectionOptions? options = null)
    {
        options ??= new DictationCorrectionOptions();
        return NativeTextRules.Invoke<string>(new
        {
            Operation = "clean_final",
            Text = text ?? string.Empty,
            options.RemoveFillers,
            options.RemoveRepetitions
        });
    }

    public static string? TryAcceptModelCorrection(
        string original, string candidate, DictationCorrectionOptions? options = null)
    {
        options ??= new DictationCorrectionOptions();
        return NativeTextRules.Invoke<string?>(new
        {
            Operation = "try_accept_model_correction",
            Original = original,
            Candidate = candidate ?? string.Empty,
            options.RemoveFillers,
            options.RemoveRepetitions
        });
    }

    public static string ExpandSnippets(string text, IReadOnlyList<SnippetItem> snippets)
    {
        if (text is null) return text!;
        return NativeTextRules.Invoke<string>(new
        {
            Operation = "expand_snippets",
            Text = text,
            Snippets = snippets.Select(item => new[] { item.Trigger ?? string.Empty, item.Expansion ?? string.Empty })
        });
    }

    // Preserve the comparison semantics of non-finite provider metrics across JSON.
    private static double? JsonMetric(double? metric) => metric switch
    {
        double value when double.IsNaN(value) => null,
        double.PositiveInfinity => double.MaxValue,
        double.NegativeInfinity => double.MinValue,
        _ => metric
    };
}
