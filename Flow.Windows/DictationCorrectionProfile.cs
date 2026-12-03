namespace Flow.Windows;

public sealed record DictationCorrectionOptions(
    bool RemoveFillers = true,
    bool RemoveRepetitions = true,
    bool ResolveSelfCorrections = true,
    bool FormatText = true,
    string Tone = "auto");

public sealed record DictationStyleSettings(
    string Work = "professional",
    string Email = "formal",
    string Code = "technical",
    string Personal = "casual")
{
    public string ForCategory(string category) => category switch
    {
        DictationStyleCatalog.WorkCategory => Work,
        DictationStyleCatalog.EmailCategory => Email,
        DictationStyleCatalog.CodeCategory => Code,
        DictationStyleCatalog.PersonalCategory => Personal,
        _ => DictationStyleCatalog.Auto
    };

    public DictationStyleSettings WithCategory(string category, string? style) => category switch
    {
        DictationStyleCatalog.WorkCategory => this with { Work = DictationStyleCatalog.Normalize(style) },
        DictationStyleCatalog.EmailCategory => this with { Email = DictationStyleCatalog.Normalize(style) },
        DictationStyleCatalog.CodeCategory => this with { Code = DictationStyleCatalog.Normalize(style) },
        DictationStyleCatalog.PersonalCategory => this with { Personal = DictationStyleCatalog.Normalize(style) },
        _ => this
    };
}

public static class DictationStyleCatalog
{
    public const string Auto = "auto";
    public const string Neutral = "neutral";
    public const string Professional = "professional";
    public const string Formal = "formal";
    public const string Concise = "concise";
    public const string Technical = "technical";
    public const string Casual = "casual";

    public const string WorkCategory = "work";
    public const string EmailCategory = "email";
    public const string CodeCategory = "code";
    public const string PersonalCategory = "personal";
    public const string ChatCategory = "chat";
    public const string GenericCategory = "generic";

    public static string Normalize(string? style) => EvaluateStyle("normalize_style", style);
    public static string DisplayName(string? style) => EvaluateStyle("style_display_name", style);
    public static string Instruction(string? style) => EvaluateStyle("style_instruction", style);
    public static string DefaultForCategory(string category) => EvaluateCategory("default_for_category", category);
    public static string CategoryLabel(string category) => EvaluateCategory("category_label", category);

    private static string EvaluateStyle(string operation, string? style)
        => NativeTextRules.Invoke<string>(new { Operation = operation, Style = style });

    private static string EvaluateCategory(string operation, string category)
        => NativeTextRules.Invoke<string>(new { Operation = operation, Category = category ?? string.Empty });
}

public sealed record DictationCorrectionContext(
    string? TargetAppName,
    IReadOnlyList<DictionaryEntryItem> PersonalDictionary,
    DictationCorrectionOptions Options,
    DictationStyleSettings? Styles = null)
{
    public string StyleInstruction => NativeTextRules.Invoke<string>(new
    {
        Operation = "contextual_style_instruction",
        Context = NativeTextRules.CorrectionContext(this)
    });

    public static string GetApplicationCategory(string? appName)
        => NativeTextRules.Invoke<string>(new { Operation = "application_category", AppName = appName });
}
