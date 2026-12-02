using System.Globalization;
using System.Net.Http;
using System.Text.Json;

namespace Flow.Windows;

public sealed class OpenRouterContextCorrector
{
    internal const string CredentialTarget = "Flow/OpenRouterApiKey";
    internal const string DefaultModel = "openrouter/free";
    private const string PreviousDefault = "openai/gpt-oss-20b:free";
    private static readonly HttpClient CatalogClient = new()
    {
        Timeout = TimeSpan.FromSeconds(8)
    };

    private static string? ReadCredential() => CredentialStore.Read(CredentialTarget)
        ?? Environment.GetEnvironmentVariable("FLOW_OPENROUTER_API_KEY");

    internal static string ResolveProvider(string? saved) => saved switch
    {
        "groq" or "ollama" or "openrouter" => saved,
        _ => string.IsNullOrWhiteSpace(ReadCredential()) ? "groq" : "openrouter"
    };

    internal static string ResolveModel(string? saved) =>
        IsValidModelName(saved) && !string.Equals(saved!.Trim(), PreviousDefault, StringComparison.Ordinal)
            ? saved.Trim()
            : DefaultModel;

    internal static bool IsValidModelName(string? model)
    {
        if (string.IsNullOrWhiteSpace(model)) return false;
        model = model.Trim();
        if (model == DefaultModel) return true;
        if (!model.EndsWith(":free", StringComparison.Ordinal) || model.Length > 160) return false;
        var slug = model[..^5];
        var separator = slug.IndexOf('/');
        return separator > 0 && separator < slug.Length - 1
            && slug.IndexOf('/', separator + 1) < 0
            && slug.All(c => char.IsAsciiLetterOrDigit(c) || c is '/' or '.' or '_' or '-');
    }

    internal static async Task<IReadOnlyList<string>> ListFreeModelsAsync()
    {
        using var response = await CatalogClient.GetAsync("https://openrouter.ai/api/v1/models");
        response.EnsureSuccessStatusCode();
        using var catalog = JsonDocument.Parse(await response.Content.ReadAsStringAsync());
        var models = new SortedSet<string>(StringComparer.Ordinal);
        foreach (var model in catalog.RootElement.GetProperty("data").EnumerateArray())
        {
            var id = model.GetProperty("id").GetString();
            if (id is null || id == DefaultModel || !IsValidModelName(id)) continue;
            if (model.TryGetProperty("architecture", out var architecture)
                && architecture.TryGetProperty("output_modalities", out var outputs)
                && outputs.ValueKind == JsonValueKind.Array
                && outputs.EnumerateArray().Any(output => output.GetString() == "text")
                && model.TryGetProperty("pricing", out var pricing)
                && IsZeroPrice(pricing, "prompt") && IsZeroPrice(pricing, "completion"))
                models.Add(id);
        }

        return [DefaultModel, .. models];
    }

    private static bool IsZeroPrice(JsonElement pricing, string field) =>
        pricing.TryGetProperty(field, out var value)
        && decimal.TryParse(value.ToString(), NumberStyles.Float, CultureInfo.InvariantCulture, out var amount)
        && amount == 0;

    internal async Task<(string? Text, string? Notice)> TryCorrectAsync(
        string transcript,
        DictationCorrectionContext? context,
        string? model,
        CancellationToken cancellationToken)
    {
        if (string.IsNullOrWhiteSpace(transcript)) return (transcript, null);
        if (!IsValidModelName(model)) return (null, "Elige un modelo gratuito de OpenRouter.");
        var apiKey = ReadCredential();
        if (string.IsNullOrWhiteSpace(apiKey)) return (null, "Falta la credencial de OpenRouter.");

        var correctionContext = context ?? new DictationCorrectionContext(null, [], new DictationCorrectionOptions());
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
        timeout.CancelAfter(TimeSpan.FromSeconds(12));
        try
        {
            var result = await RustCore.EngineAsync<string>(
                RustCore.CorrectionRequest("openrouter_correct", transcript, correctionContext, apiKey, model!.Trim()),
                null,
                timeout.Token);
            return result.Error switch
            {
                "rate_limit" => (null, "OpenRouter alcanzó su límite de peticiones."),
                _ when result.Status is 401 or 403 => (null, "OpenRouter rechazó la credencial."),
                null when result.Available => (result.Value, null),
                _ => (null, "OpenRouter no pudo corregir el dictado.")
            };
        }
        catch (OperationCanceledException) when (!cancellationToken.IsCancellationRequested)
        {
            return (null, "OpenRouter tardó demasiado y se conservó el dictado.");
        }
    }
}
