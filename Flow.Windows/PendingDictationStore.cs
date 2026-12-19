using System.IO;
using System.Text.Json;

namespace Flow.Windows;

internal sealed record PendingDictation(Guid Id, DateTimeOffset CreatedAt, double DurationSeconds,
    string? AppName, string Provider, string Model);

// The WAV is published last, so an interrupted write is never offered for recovery.
internal sealed class PendingDictationStore(string dataRoot)
{
    private readonly string _directory = Path.Combine(dataRoot, "pending-dictations");
    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);
    private string WavePath(Guid id) => Path.Combine(_directory, id.ToString("N") + ".wav");
    private string MetadataPath(Guid id) => Path.Combine(_directory, id.ToString("N") + ".json");

    public async Task<PendingDictation> SaveAsync(byte[] wave, double duration, string? app, string provider, string model)
    {
        if (wave.Length <= 44) throw new ArgumentException("El audio está vacío.", nameof(wave));
        Directory.CreateDirectory(_directory);
        var item = new PendingDictation(Guid.NewGuid(), DateTimeOffset.UtcNow, duration, app, provider, model);
        var wavePath = WavePath(item.Id);
        var metadataPath = MetadataPath(item.Id);
        var temporary = wavePath + ".tmp";
        try
        {
            await File.WriteAllTextAsync(metadataPath, JsonSerializer.Serialize(item, JsonOptions));
            await using (var stream = new FileStream(temporary, FileMode.CreateNew, FileAccess.Write, FileShare.None,
                64 * 1024, FileOptions.Asynchronous | FileOptions.WriteThrough))
            {
                await stream.WriteAsync(wave);
                await stream.FlushAsync();
                stream.Flush(flushToDisk: true);
            }
            File.Move(temporary, wavePath);
            return item;
        }
        catch
        {
            if (File.Exists(temporary)) File.Delete(temporary);
            if (!File.Exists(wavePath) && File.Exists(metadataPath)) File.Delete(metadataPath);
            throw;
        }
    }

    public IReadOnlyList<PendingDictation> List()
    {
        if (!Directory.Exists(_directory)) return [];
        var result = new List<PendingDictation>();
        foreach (var wave in Directory.EnumerateFiles(_directory, "*.wav"))
        {
            if (!Guid.TryParseExact(Path.GetFileNameWithoutExtension(wave), "N", out var id)) continue;
            try
            {
                var item = JsonSerializer.Deserialize<PendingDictation>(File.ReadAllText(MetadataPath(id)), JsonOptions);
                if (item is not null && item.Id == id) { result.Add(item); continue; }
            }
            catch (Exception error) when (error is IOException or JsonException or UnauthorizedAccessException) { }
            // Recover the audio even if metadata was lost.
            result.Add(new PendingDictation(id, File.GetCreationTimeUtc(wave), 0, null, "groq", GroqTranscriber.Model));
        }
        return result.OrderBy(item => item.CreatedAt).ToArray();
    }

    public Task<byte[]> ReadAsync(Guid id) => File.ReadAllBytesAsync(WavePath(id));

    public void Delete(Guid id)
    {
        File.Delete(WavePath(id));
        if (File.Exists(MetadataPath(id))) File.Delete(MetadataPath(id));
    }
}
