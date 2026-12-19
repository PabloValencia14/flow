using System.Diagnostics;
using System.IO;
using System.Net.Http;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text.Json;

namespace Flow.Windows;

public sealed class FlowClient : IAsyncDisposable
{
    private const string ServerUrlSetting = "flowhub_server_url";
    private const long WordMinInitialMilliseconds = 450;
    private const long WordMinDeltaMilliseconds = 240;
    private const long CloudWordMinInitialMilliseconds = 700;
    private const long CloudWordMinDeltaMilliseconds = 900;
    private const long WordMaxTailMilliseconds = 4_500;
    private const long WordCommitKeepTailMilliseconds = 1_500;
    private const long WordPollMilliseconds = 120;
    private const long CloudWordPollMilliseconds = 250;
    private const long BlockPreviewWindowMilliseconds = 3_200;
    private const long BlockPreviewStepMilliseconds = 2_200;
    private const long BlockPreviewOverlapMilliseconds = 1_800;
    private const long BlockPreviewPollMilliseconds = 800;
    private const long CloudBlockStepMilliseconds = 2_600;
    private const long CloudBlockOverlapMilliseconds = 1_400;
    private const long CloudBlockPollMilliseconds = 900;
    private const long FinalFullWindowMilliseconds = 28_000;
    private const long FinalTailSliceMilliseconds = 22_000;
    private readonly Action<string> _status;
    private readonly AudioCapture _audio;
    private readonly GroqTranscriber _transcriber = new(new HttpClient());
    private readonly GroqContextCorrector _contextCorrector = new(new HttpClient());
    private readonly OpenRouterContextCorrector _openRouterCorrector = new();
    private readonly LocalOllamaCorrector _localCorrector = new();
    private readonly GroqMeetingAnalyzer _meetingAnalyzer = new(new HttpClient());
    private readonly ClipboardDelivery _delivery = new();
    private readonly LocalOutbox _outbox = new();
    private readonly HttpClient _syncHttp = new();
    private readonly SemaphoreSlim _syncLock = new(1, 1);
    private readonly CancellationTokenSource _syncShutdown = new();
    private readonly SemaphoreSlim _whisperCacheLock = new(1, 1);
    private readonly Stopwatch _recordingWatch = new();
    private LocalWhisperSession? _cachedWhisperSession;
    private LocalWhisperSession? _localWhisperSession;
    private Task<LocalWhisperSession>? _localSessionTask;
    private CancellationTokenSource? _localPreviewCancellation;
    private Task? _localPreviewTask;
    private Task? _captureCleanupTask;
    private readonly SemaphoreSlim _localPreviewLock = new(1, 1);
    private DictationCorrectionContext? _activeCorrectionContext;
    private string _activeTranscriptionProvider = "groq";
    private string _activeTranscriptionModel = GroqTranscriber.Model;
    private string _activePreviewMode = "word";
    private string _activeCorrectionProvider = "groq";
    private string _activeCorrectionModel = GroqContextCorrector.Model;
    private long _localProcessedEndBytes;
    private long _localNextEndBytes;
    private long _localTailStartByte;
    private long _localLastWordSampleEndBytes;
    private string _localCommittedText = string.Empty;
    private string _localRawTranscript = string.Empty;
    private bool _isFinishing;
    private DateTimeOffset _nextCloudPreviewAt = DateTimeOffset.MinValue;
    private readonly PendingDictationStore _pendingDictations = new(LocalOutbox.DataRoot);
    private nint _pasteTargetWindow;
    private nint _pasteActivationSource;
    private string? _lastTargetAppName;

    public FlowClient(Action<string> status)
    {
        _status = status;
        // Load the selected endpoint before the global shortcut can be used,
        // so a resident/background launch records with the saved microphone.
        var savedDeviceId = _outbox.GetSettingAsync(FlowSettingKeys.AudioInputDevice)
            .GetAwaiter()
            .GetResult();
        _audio = new AudioCapture(savedDeviceId);
    }

    public bool IsRecording { get; private set; }
    internal bool IsFinishingDictation => _isFinishing;
    public string LocalDatabasePath => _outbox.DatabasePath;
    public string CurrentMicrophoneName => _audio.InputDeviceName;
    public TimeSpan CurrentRecordingDuration => _recordingWatch.Elapsed;
    public LocalOutbox Outbox => _outbox;
    public string ActiveTranscriptPreviewMode => _activePreviewMode;

    public event Action<string>? TranscriptPreviewChanged;
    internal event Action? CorrectionStarted;
    public event Action<string>? CaptureStatusChanged
    {
        add => _audio.CaptureStatusChanged += value;
        remove => _audio.CaptureStatusChanged -= value;
    }

    public Task<List<MeetingHistoryItem>> GetMeetingsAsync() => _outbox.GetMeetingsAsync();

    public Task<MeetingHistoryItem> ImportMeetingAsync(string path, string? title, CancellationToken cancellationToken = default) =>
        new MeetingProcessor(_outbox, _transcriber, _meetingAnalyzer)
            .ImportAsync(path, title, DeviceId, _status, cancellationToken);

    public void SetPasteTarget(nint windowHandle, string? appName = null, nint activationSource = 0)
    {
        _pasteTargetWindow = windowHandle;
        _lastTargetAppName = appName;
        _pasteActivationSource = activationSource;
    }

    public void ChangeMicrophone(string? deviceId) => _audio.ChangeDevice(deviceId);

    public event Action<float>? AudioLevelChanged
    {
        add => _audio.LevelChanged += value;
        remove => _audio.LevelChanged -= value;
    }

    public async Task StartDictationAsync()
    {
        if (IsRecording || _isFinishing) return;
        if (_captureCleanupTask is { } cleanup)
        {
            try { await cleanup; }
            finally { _captureCleanupTask = null; }
        }

        _activeTranscriptionProvider = await _outbox.GetSettingAsync(FlowSettingKeys.TranscriptionProvider, "groq") == "whisper"
            ? "whisper"
            : "groq";
        _activeTranscriptionModel = _activeTranscriptionProvider == "whisper"
            ? await _outbox.GetSettingAsync(FlowSettingKeys.TranscriptionModel, LocalWhisperTranscriber.DefaultModel) ?? LocalWhisperTranscriber.DefaultModel
            : GroqTranscriber.Model;
        _activePreviewMode = string.Equals(
            await _outbox.GetSettingAsync(FlowSettingKeys.TranscriptPreviewMode, "word"),
            "block",
            StringComparison.OrdinalIgnoreCase)
            ? "block"
            : "word";
        _activeCorrectionProvider = OpenRouterContextCorrector.ResolveProvider(
            await _outbox.GetSettingAsync(FlowSettingKeys.CorrectionProvider));
        _activeCorrectionModel = _activeCorrectionProvider switch
        {
            "ollama" => await _outbox.GetSettingAsync(FlowSettingKeys.OllamaModel, LocalOllamaCorrector.DefaultModel)
                        ?? LocalOllamaCorrector.DefaultModel,
            "openrouter" => OpenRouterContextCorrector.ResolveModel(
                await _outbox.GetSettingAsync(FlowSettingKeys.OpenRouterModel)),
            _ => GroqContextCorrector.Model
        };
        _activeCorrectionContext = await BuildCorrectionContextAsync();

        if (_activeTranscriptionProvider == "whisper" && !LocalWhisperTranscriber.IsModelInstalled(_activeTranscriptionModel))
            throw new InvalidOperationException($"Falta el modelo Whisper «{_activeTranscriptionModel}». Descárgalo en Ajustes > Modelos locales.");

        _localSessionTask = _activeTranscriptionProvider == "whisper"
            ? GetOrOpenLocalSessionAsync(_activeTranscriptionModel)
            : null;

        _recordingWatch.Restart();
        try
        {
            _audio.Start();
            IsRecording = true;
            SoundManager.PlayStart();
            _status(_activeTranscriptionProvider == "whisper"
                ? $"Escuchando con «{_audio.InputDeviceName}» · Whisper local ({(_activePreviewMode == "block" ? "en bloque" : "palabra por palabra")})."
                : $"Escuchando con «{_audio.InputDeviceName}» · Groq ({(_activePreviewMode == "block" ? "en bloque" : "palabra por palabra")}).");
            _nextCloudPreviewAt = DateTimeOffset.MinValue;
            _localProcessedEndBytes = 0;
            _localNextEndBytes = 0;
            _localTailStartByte = 0;
            _localLastWordSampleEndBytes = 0;
            _localCommittedText = string.Empty;
            _localRawTranscript = string.Empty;
            _localPreviewCancellation = new CancellationTokenSource();
            _localPreviewTask = RunLocalPreviewAsync(_localPreviewCancellation.Token);
        }
        catch
        {
            await CleanupLocalSessionAsync();
            _recordingWatch.Reset();
            throw;
        }
    }

    public async Task<DictationOutcome> FinishDictationAsync()
    {
        if (!IsRecording) return DictationOutcome.NoText;
        IsRecording = false;
        _isFinishing = true;
        _recordingWatch.Stop();
        SoundManager.PlayStop();

        try
        {
            var durationSeconds = _recordingWatch.Elapsed.TotalSeconds;
            _localPreviewCancellation?.Cancel();
            var snapshot = await _audio.StopAsSnapshotAsync();
            await WaitForPreviewAsync();

            if (snapshot.TotalLengthBytes < 1_100)
            {
                _status($"«{_audio.InputDeviceName}» no entregó audio suficiente. Prueba otro micrófono en Ajustes.");
                return DictationOutcome.NoText;
            }

            var previewFallback = DictationTextProcessor.RemoveAsrArtifacts(_localRawTranscript);
            string text;
            try
            {
                if (_activeTranscriptionProvider == "whisper")
                {
                    text = await TranscribeFinalLocalAsync(snapshot, CancellationToken.None);
                    _activeTranscriptionModel = _localWhisperSession?.ModelIdentifier ?? _activeTranscriptionModel;
                }
                else
                {
                    // Long recordings may take noticeable time to resample.
                    var wav = await Task.Run(() => AudioCapture.ToWhisperWave(snapshot, 0, snapshot.Raw.Length));
                    if (!AudioCapture.HasSpeechEnergy(wav) && string.IsNullOrWhiteSpace(previewFallback))
                    {
                        LogDiagnostic($"finish provider=groq skipped=no_speech_energy bytes={wav.Length}");
                        _status("No se detectó voz en el audio.");
                        return DictationOutcome.NoText;
                    }

                    _status("Transcribiendo con Groq…");
                    text = await TranscribeGroqAudioAsync(wav);
                }
            }
            catch (Exception error) when (error is InvalidOperationException or HttpRequestException or OperationCanceledException or JsonException)
            {
                LogDiagnostic($"finish provider={_activeTranscriptionProvider} final_failed type={error.GetType().Name}");
                return await SavePendingDictationAsync(snapshot, durationSeconds);
            }
            if (string.IsNullOrWhiteSpace(text) && (_activeTranscriptionProvider == "groq" || !string.IsNullOrWhiteSpace(previewFallback)))
                return await SavePendingDictationAsync(snapshot, durationSeconds);
            if (string.IsNullOrWhiteSpace(text))
            {
                LogDiagnostic($"finish provider={_activeTranscriptionProvider} empty_transcript=true preview_len={_localRawTranscript.Length}");
                _status(_activeTranscriptionProvider == "whisper" ? "Whisper local no devolvió texto." : "Groq no devolvió texto.");
                return DictationOutcome.NoText;
            }

            CorrectionStarted?.Invoke();
            _status(_activeCorrectionProvider switch
            {
                "ollama" => "Corrigiendo en el equipo con Ollama…",
                "openrouter" => "Corrigiendo el dictado con OpenRouter…",
                _ => "Entendiendo el contexto y corrigiendo el dictado…"
            });
            var correctionOptions = _activeCorrectionContext?.Options ?? await _outbox.GetCorrectionOptionsAsync();
            var correctionInput = DictationTextProcessor.PrepareForCorrection(text, correctionOptions);
            string? correctedText = null;
            string? correctionNotice = null;
            try
            {
                if (_activeCorrectionProvider == "ollama")
                {
                    try
                    {
                        await LocalOllamaCorrector.EnsureServerRunningAsync(CancellationToken.None);
                        correctedText = await _localCorrector.TryCorrectAsync(
                            correctionInput, _activeCorrectionContext, _activeCorrectionModel, CancellationToken.None);
                        if (correctedText is not null) _activeCorrectionModel = $"ollama:{_activeCorrectionModel}";
                    }
                    catch (Exception error) when (error is HttpRequestException or InvalidOperationException or JsonException or TaskCanceledException)
                    {
                        correctionNotice = error.Message.Contains("404", StringComparison.Ordinal)
                            ? $"Falta el modelo Ollama «{_activeCorrectionModel}»."
                            : "Ollama no está disponible.";
                    }
                }
                else if (_activeCorrectionProvider == "openrouter")
                {
                    (correctedText, correctionNotice) = await _openRouterCorrector.TryCorrectAsync(
                        correctionInput, _activeCorrectionContext, _activeCorrectionModel, CancellationToken.None);
                    if (correctedText is not null)
                        _activeCorrectionModel = $"openrouter:{_activeCorrectionModel}";
                }
                else
                {
                    using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(12));
                    try
                    {
                        correctedText = await _contextCorrector.TryCorrectAsync(correctionInput, _activeCorrectionContext, timeout.Token);
                    }
                    catch (OperationCanceledException) when (timeout.IsCancellationRequested)
                    {
                        correctionNotice = "La corrección de Groq agotó el tiempo de espera.";
                    }
                }

            }
            catch (Exception error) when (error is HttpRequestException or InvalidOperationException or JsonException or OperationCanceledException)
            {
                correctedText = null;
                correctionNotice = "La corrección no estuvo disponible. Se conservó la transcripción.";
                LogDiagnostic($"correction_failed type={error.GetType().Name}");
            }

            var snippets = await _outbox.GetSnippetsAsync();
            var cleanText = DictationTextProcessor.CleanFinal(correctedText ?? correctionInput, correctionOptions);
            var finalText = DictationTextProcessor.ExpandSnippets(cleanText, snippets);
            if (string.IsNullOrWhiteSpace(finalText))
            {
                finalText = DictationTextProcessor.CleanFinal(text, correctionOptions);
                finalText = DictationTextProcessor.ExpandSnippets(finalText, snippets);
            }
            if (string.IsNullOrWhiteSpace(finalText))
            {
                LogDiagnostic($"finish provider={_activeTranscriptionProvider} empty_final_text=true");
                _status("No se obtuvo texto utilizable del dictado.");
                return DictationOutcome.NoText;
            }
            if (finalText == cleanText && correctionOptions.FormatText &&
                DictationCorrectionContext.GetApplicationCategory(_lastTargetAppName) != DictationStyleCatalog.CodeCategory &&
                RustCore.TryInvoke<string>(new { operation = "finish_prose", text = finalText, options = correctionOptions }, out var punctuated))
            {
                finalText = punctuated;
            }

            var dictationId = Guid.NewGuid();
            await PersistDictationAsync(dictationId, finalText, text, durationSeconds, _lastTargetAppName,
                DateTimeOffset.UtcNow, _activeTranscriptionModel, correctedText is null ? null : _activeCorrectionModel);

            try
            {
                await _delivery.PasteAsync(finalText, _pasteTargetWindow, _pasteActivationSource);
                SoundManager.PlayPaste();
                const string deliveryNotice = "Texto insertado y guardado.";
                if (correctedText is null) correctionNotice ??= "Se aplicó la limpieza local.";
                _status($"{deliveryNotice} {correctionNotice}".Trim());
                return DictationOutcome.Pasted;
            }
            catch (Exception pasteError)
            {
                LogDiagnostic($"paste_failed id={dictationId} err={pasteError.GetType().Name}");
                const string saved = "Guardado en el historial";
                _status($"{saved}. No se pudo pegar: {pasteError.Message}");
                return DictationOutcome.Saved;
            }
        }
        finally
        {
            await CleanupLocalSessionAsync();
            _isFinishing = false;
        }
    }

    private async Task<DictationOutcome> SavePendingDictationAsync(AudioCaptureSnapshot snapshot, double duration)
    {
        var wave = await Task.Run(() => AudioCapture.ToWhisperWave(snapshot, 0, snapshot.Raw.Length));
        await _pendingDictations.SaveAsync(wave, duration, _lastTargetAppName,
            _activeTranscriptionProvider, _activeTranscriptionModel);
        LogDiagnostic($"finish provider={_activeTranscriptionProvider} audio_pending=true");
        _status("La transcripción falló. El audio completo está guardado en Dictados > Recuperar audio.");
        return DictationOutcome.Pending;
    }

    private async Task PersistDictationAsync(Guid id, string finalText, string raw, double duration,
        string? appName, DateTimeOffset createdAt, string transcriptionModel, string? correctionModel)
    {
        var dictationId = id.ToString();
        var payload = new
        {
            dictationId, text = finalText, rawTranscript = raw, durationSeconds = duration,
            appName, deviceId = DeviceId, createdAt, transcriptionModel, correctionModel
        };
        // Rust writes the history and its sync event in one transaction.
        if (!RustCore.TryInvoke<string>(new { operation = "store_write", database = _outbox.DatabasePath, layout = "windows", entity = "dictations", entityId = dictationId, mutation = "create", payload }, out _, strict: true))
        {
            await _outbox.SaveDictationAsync(dictationId, finalText, raw, duration, appName);
            await _outbox.EnqueueAsync("dictations", dictationId, "create", payload);
        }
    }

    internal int PendingDictationCount => _pendingDictations.List().Count;

    internal async Task<(int Recovered, int Failed)> RecoverPendingDictationsAsync()
    {
        if (IsRecording || _isFinishing) throw new InvalidOperationException("Hay un dictado en curso.");
        _isFinishing = true;
        var recovered = 0;
        var failed = 0;
        try
        {
            foreach (var item in _pendingDictations.List())
            {
                try
                {
                    if (await _outbox.ContainsDictationAsync(item.Id.ToString()))
                    {
                        _pendingDictations.Delete(item.Id);
                        recovered++;
                        continue;
                    }
                    var wave = await _pendingDictations.ReadAsync(item.Id);
                    string raw;
                    if (item.Provider == "whisper")
                    {
                        using var session = await Task.Run(() => LocalWhisperTranscriber.OpenSession(item.Model));
                        raw = await session.TranscribeFinalAsync(wave, CancellationToken.None);
                    }
                    else
                    {
                        raw = await TranscribeGroqAudioAsync(wave);
                    }
                    if (string.IsNullOrWhiteSpace(raw)) throw new InvalidOperationException("El motor no devolvió texto.");
                    var options = await _outbox.GetCorrectionOptionsAsync();
                    var cleaned = DictationTextProcessor.CleanFinal(DictationTextProcessor.PrepareForCorrection(raw, options), options);
                    cleaned = DictationTextProcessor.ExpandSnippets(cleaned, await _outbox.GetSnippetsAsync());
                    if (string.IsNullOrWhiteSpace(cleaned)) throw new InvalidOperationException("El texto recuperado está vacío.");
                    if (options.FormatText && RustCore.TryInvoke<string>(new { operation = "finish_prose", text = cleaned, options }, out var punctuated))
                        cleaned = punctuated;
                    if (string.IsNullOrWhiteSpace(cleaned)) throw new InvalidOperationException("El texto recuperado está vacío.");
                    await PersistDictationAsync(item.Id, cleaned, raw, item.DurationSeconds, item.AppName,
                        item.CreatedAt, item.Model, null);
                    _pendingDictations.Delete(item.Id);
                    recovered++;
                }
                catch (Exception error) when (error is IOException or UnauthorizedAccessException or InvalidOperationException or HttpRequestException or OperationCanceledException or JsonException)
                {
                    LogDiagnostic($"recovery_failed type={error.GetType().Name}");
                    failed++;
                }
            }
            return (recovered, failed);
        }
        finally { _isFinishing = false; }
    }

    public void CancelDictation()
    {
        if (!IsRecording) return;
        IsRecording = false;
        _recordingWatch.Reset();
        _localPreviewCancellation?.Cancel();
        _captureCleanupTask = CleanupCancelledCaptureAsync();
        SoundManager.PlayStop();
        _status("Dictado cancelado.");
    }

    private async Task<DictationCorrectionContext> BuildCorrectionContextAsync()
    {
        var options = await _outbox.GetCorrectionOptionsAsync();
        var styles = await _outbox.GetStyleSettingsAsync();
        var dictionary = await _outbox.GetDictionaryEntriesAsync();
        return new DictationCorrectionContext(_lastTargetAppName, dictionary, options, styles);
    }

    public async Task PrewarmLocalWhisperAsync(string model)
    {
        if (!LocalWhisperTranscriber.IsModelInstalled(model)) return;
        try { await GetOrOpenLocalSessionAsync(model); }
        catch { }
    }

    private async Task<LocalWhisperSession> GetOrOpenLocalSessionAsync(string model)
    {
        await _whisperCacheLock.WaitAsync();
        try
        {
            if (_cachedWhisperSession is not null &&
                string.Equals(_cachedWhisperSession.Model, model, StringComparison.OrdinalIgnoreCase))
            {
                return _cachedWhisperSession;
            }

            _cachedWhisperSession?.Dispose();
            _cachedWhisperSession = null;
            var created = await Task.Run(() => LocalWhisperTranscriber.OpenSession(model));
            _cachedWhisperSession = created;
            return created;
        }
        finally
        {
            _whisperCacheLock.Release();
        }
    }

    private async Task<LocalWhisperSession?> EnsureLocalSessionAsync(CancellationToken cancellationToken)
    {
        if (_localWhisperSession is not null) return _localWhisperSession;
        if (_localSessionTask is null) return null;
        _localWhisperSession = await _localSessionTask.WaitAsync(cancellationToken);
        return _localWhisperSession;
    }

    private async Task RunLocalPreviewAsync(CancellationToken cancellationToken)
    {
        try
        {
            if (_activeTranscriptionProvider == "whisper")
                await EnsureLocalSessionAsync(cancellationToken);

            var isCloud = _activeTranscriptionProvider != "whisper";
            if (_activePreviewMode == "block")
            {
                var blockPollMs = isCloud ? CloudBlockPollMilliseconds : BlockPreviewPollMilliseconds;
                while (true)
                {
                    await Task.Delay(TimeSpan.FromMilliseconds(blockPollMs), cancellationToken);
                    try
                    {
                        await ProcessLocalBlocksAsync(_audio.GetSnapshot(0, 0), cancellationToken);
                    }
                    catch (GroqRateLimitException)
                    {
                        await Task.Delay(TimeSpan.FromMilliseconds(3_000), cancellationToken);
                    }
                    catch (Exception error) when (isCloud && error is HttpRequestException or InvalidOperationException or JsonException)
                    {
                        if (error.Message.Contains("Falta la credencial", StringComparison.Ordinal)) return;
                        await Task.Delay(TimeSpan.FromMilliseconds(1_500), cancellationToken);
                    }
                }
            }

            var wordPollMs = isCloud ? CloudWordPollMilliseconds : WordPollMilliseconds;
            while (true)
            {
                try
                {
                    await ProcessLocalWordTailAsync(cancellationToken);
                }
                catch (GroqRateLimitException)
                {
                    await Task.Delay(TimeSpan.FromMilliseconds(3_000), cancellationToken);
                }
                catch (Exception error) when (isCloud && error is HttpRequestException or InvalidOperationException or JsonException)
                {
                    if (error.Message.Contains("Falta la credencial", StringComparison.Ordinal)) return;
                    await Task.Delay(TimeSpan.FromMilliseconds(1_500), cancellationToken);
                }
                await Task.Delay(TimeSpan.FromMilliseconds(wordPollMs), cancellationToken);
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested) { }
    }

    private async Task<IReadOnlyList<LocalWhisperSegment>> TranscribePreviewSliceAsync(byte[] wav, CancellationToken cancellationToken)
    {
        if (!AudioCapture.HasSpeechEnergy(wav)) return [];
        if (_activeTranscriptionProvider == "whisper")
        {
            var session = await EnsureLocalSessionAsync(cancellationToken);
            return session is null ? [] : await session.TranscribePreviewAsync(wav, cancellationToken);
        }
        // Avoid exhausting the cloud quota with repeated overlapping uploads.
        var delay = _nextCloudPreviewAt - DateTimeOffset.UtcNow;
        if (delay > TimeSpan.Zero) await Task.Delay(delay, cancellationToken);
        _nextCloudPreviewAt = DateTimeOffset.UtcNow.AddSeconds(4);
        try
        {
            return await _transcriber.TranscribePreviewAsync(wav, _activePreviewMode == "word", cancellationToken);
        }
        catch (GroqRateLimitException)
        {
            _nextCloudPreviewAt = DateTimeOffset.UtcNow.AddSeconds(15);
            throw;
        }
    }

    private async Task ProcessLocalWordTailAsync(CancellationToken cancellationToken)
    {
        if (_activeTranscriptionProvider == "whisper" && await EnsureLocalSessionAsync(cancellationToken) is null)
            return;
        await _localPreviewLock.WaitAsync(cancellationToken);
        try
        {
            var probe = _audio.GetSnapshot(0, 0);
            if (probe.TotalLengthBytes == 0) return;

            var bytesPerSecond = Math.Max(probe.Format.AverageBytesPerSecond,
                probe.Format.SampleRate * Math.Max(1, probe.Format.BlockAlign));
            var blockAlign = Math.Max(1, probe.Format.BlockAlign);
            long ToAlignedBytes(long milliseconds)
            {
                var bytes = (long)Math.Round(bytesPerSecond * milliseconds / 1_000d);
                return Math.Max(blockAlign, bytes - bytes % blockAlign);
            }

            var isCloud = _activeTranscriptionProvider != "whisper";
            var minInitialBytes = ToAlignedBytes(isCloud ? CloudWordMinInitialMilliseconds : WordMinInitialMilliseconds);
            var minDeltaBytes = ToAlignedBytes(isCloud ? CloudWordMinDeltaMilliseconds : WordMinDeltaMilliseconds);
            var maxTailBytes = ToAlignedBytes(WordMaxTailMilliseconds);
            var keepTailBytes = ToAlignedBytes(WordCommitKeepTailMilliseconds);

            var totalBytes = probe.TotalLengthBytes - probe.TotalLengthBytes % blockAlign;
            var availableTailBytes = totalBytes - _localTailStartByte;
            if (availableTailBytes < minInitialBytes) return;
            if (_localLastWordSampleEndBytes > 0 && totalBytes - _localLastWordSampleEndBytes < minDeltaBytes) return;

            var windowEndByte = Math.Min(totalBytes, _localTailStartByte + maxTailBytes);
            windowEndByte -= windowEndByte % blockAlign;
            if (windowEndByte <= _localTailStartByte) return;

            var windowSlice = _audio.GetSnapshot(_localTailStartByte, windowEndByte);
            var wav = AudioCapture.ToWhisperWave(windowSlice, 0, windowSlice.Raw.Length);
            if (wav.Length <= 44) return;

            var segments = await TranscribePreviewSliceAsync(wav, cancellationToken);
            cancellationToken.ThrowIfCancellationRequested();
            _localLastWordSampleEndBytes = windowEndByte;

            var tailText = string.Join(" ", segments.Select(segment => segment.Text)).Trim();
            if (!string.IsNullOrWhiteSpace(tailText))
            {
                _localRawTranscript = CombineCommittedAndTail(_localCommittedText, tailText);
                TranscriptPreviewChanged?.Invoke(_localRawTranscript);
                _status(isCloud ? "Transcripción en curso (Groq)…" : "Transcripción local en curso…");
            }

            // Keep the active phrase tail <= ~4.5 s so preview stays responsive and bounded.
            var processedTailBytes = windowEndByte - _localTailStartByte;
            if (processedTailBytes >= maxTailBytes)
            {
                var windowDurationMs = processedTailBytes * 1_000d / bytesPerSecond;
                var commitThresholdMs = Math.Max(1_000d, windowDurationMs - WordCommitKeepTailMilliseconds);
                var commitSegments = segments
                    .Where(segment => segment.End.TotalMilliseconds > 250 && segment.End.TotalMilliseconds <= commitThresholdMs)
                    .ToList();

                if (commitSegments.Count > 0)
                {
                    var committedChunk = string.Join(" ", commitSegments.Select(segment => segment.Text)).Trim();
                    _localCommittedText = CombineCommittedAndTail(_localCommittedText, committedChunk);
                    var commitAdvanceBytes = ToAlignedBytes((long)Math.Round(commitSegments[^1].End.TotalMilliseconds));
                    _localTailStartByte = Math.Min(windowEndByte - keepTailBytes, _localTailStartByte + commitAdvanceBytes);
                    _localTailStartByte -= _localTailStartByte % blockAlign;
                }
                else
                {
                    if (!string.IsNullOrWhiteSpace(tailText))
                        _localCommittedText = CombineCommittedAndTail(_localCommittedText, tailText);
                    _localTailStartByte = Math.Max(_localTailStartByte, windowEndByte - keepTailBytes);
                    _localTailStartByte -= _localTailStartByte % blockAlign;
                }
            }
        }
        finally
        {
            _localPreviewLock.Release();
        }
    }

    private async Task ProcessLocalBlocksAsync(AudioCaptureSnapshot snapshot, CancellationToken cancellationToken)
    {
        if (_activeTranscriptionProvider == "whisper" && await EnsureLocalSessionAsync(cancellationToken) is null)
            return;
        if (snapshot.TotalLengthBytes == 0) return;
        await _localPreviewLock.WaitAsync(cancellationToken);
        try
        {
            var bytesPerSecond = Math.Max(snapshot.Format.AverageBytesPerSecond,
                snapshot.Format.SampleRate * Math.Max(1, snapshot.Format.BlockAlign));
            var blockAlign = Math.Max(1, snapshot.Format.BlockAlign);
            long ToAlignedBytes(long milliseconds)
            {
                var bytes = (long)Math.Round(bytesPerSecond * milliseconds / 1_000d);
                return Math.Max(blockAlign, bytes - bytes % blockAlign);
            }

            var isCloud = _activeTranscriptionProvider != "whisper";
            var firstWindowBytes = ToAlignedBytes(BlockPreviewWindowMilliseconds);
            var stepBytes = ToAlignedBytes(isCloud ? CloudBlockStepMilliseconds : BlockPreviewStepMilliseconds);
            var overlapBytes = ToAlignedBytes(isCloud ? CloudBlockOverlapMilliseconds : BlockPreviewOverlapMilliseconds);
            if (_localNextEndBytes == 0) _localNextEndBytes = firstWindowBytes;

            while (_localProcessedEndBytes < snapshot.TotalLengthBytes)
            {
                cancellationToken.ThrowIfCancellationRequested();
                var totalBytes = snapshot.TotalLengthBytes - snapshot.TotalLengthBytes % blockAlign;
                if (totalBytes < _localNextEndBytes) break;

                var endByte = _localNextEndBytes;
                if (endByte <= _localProcessedEndBytes) break;
                var startByte = Math.Max(0, _localProcessedEndBytes - overlapBytes);
                startByte -= startByte % blockAlign;
                var window = _audio.GetSnapshot(startByte, endByte);
                var wav = AudioCapture.ToWhisperWave(window, 0, window.Raw.Length);
                var segments = await TranscribePreviewSliceAsync(wav, cancellationToken);
                cancellationToken.ThrowIfCancellationRequested();
                _localProcessedEndBytes = endByte;
                _localNextEndBytes = endByte + stepBytes;
                var chunkText = string.Join(" ", segments.Select(segment => segment.Text)).Trim();
                if (!string.IsNullOrWhiteSpace(chunkText))
                {
                    _localRawTranscript = MergeTranscriptChunks(_localRawTranscript, chunkText);
                    TranscriptPreviewChanged?.Invoke(_localRawTranscript);
                    _status(isCloud ? "Transcripción en curso (Groq)…" : "Transcripción local en curso…");
                }
            }
        }
        finally
        {
            _localPreviewLock.Release();
        }
    }

    private async Task<string> TranscribeGroqAudioAsync(byte[] wave)
    {
        const int uploadLimit = 25 * 1024 * 1024;
        if (wave.Length <= uploadLimit) return await TranscribeGroqFinalAsync(wave);

        // Groq limits upload size. Keep every interval and overlap adjacent slices.
        using var stream = new MemoryStream(wave, writable: false);
        using var reader = new NAudio.Wave.WaveFileReader(stream);
        var raw = new byte[checked((int)reader.Length)];
        reader.ReadExactly(raw);
        var snapshot = new AudioCaptureSnapshot(raw, reader.WaveFormat, raw.Length, 0);
        var align = Math.Max(1, reader.WaveFormat.BlockAlign);
        var bytesPerSecond = reader.WaveFormat.AverageBytesPerSecond;
        var step = Math.Max(align, bytesPerSecond * 600 / align * align);
        var overlap = bytesPerSecond * 1500 / 1000 / align * align;
        var merged = string.Empty;
        for (var cursor = 0; cursor < raw.Length; )
        {
            var start = Math.Max(0, cursor - overlap);
            start -= start % align;
            var end = (int)Math.Min(raw.Length, (long)cursor + step);
            end -= end % align;
            if (end <= cursor) break;
            var slice = AudioCapture.ToWhisperWave(snapshot, start, end);
            if (AudioCapture.HasSpeechEnergy(slice))
            {
                var chunk = await TranscribeGroqFinalAsync(slice);
                if (string.IsNullOrWhiteSpace(chunk)) throw new InvalidOperationException("Groq devolvió un tramo vacío.");
                merged = MergeTranscriptChunks(merged, chunk);
            }
            cursor = end;
        }
        return merged;
    }

    private async Task<string> TranscribeGroqFinalAsync(byte[] wav)
    {
        using var timeout = new CancellationTokenSource(TimeSpan.FromSeconds(Math.Clamp(45 + wav.Length / 160_000d, 50, 180)));
        int[] retrySeconds = [2, 6, 15];
        for (var attempt = 0; ; attempt++)
        {
            try { return await _transcriber.TranscribeAsync(wav, timeout.Token); }
            catch (GroqRateLimitException) when (attempt < retrySeconds.Length)
            {
                LogDiagnostic("groq_final_429_retry");
                await Task.Delay(TimeSpan.FromSeconds(retrySeconds[attempt]), timeout.Token);
            }
        }
    }

    private void LogDiagnostic(string entry)
    {
        try
        {
            var dir = Path.GetDirectoryName(_outbox.DatabasePath);
            if (string.IsNullOrWhiteSpace(dir)) return;
            Directory.CreateDirectory(dir);
            var logPath = Path.Combine(dir, "flow-diag.log");
            if (File.Exists(logPath) && new FileInfo(logPath).Length > 64 * 1024)
                File.WriteAllText(logPath, string.Empty);
            File.AppendAllText(logPath, $"[{DateTimeOffset.Now:yyyy-MM-dd HH:mm:ss}] {entry}{Environment.NewLine}");
        }
        catch { }
    }

    private async Task<string> TranscribeFinalLocalAsync(AudioCaptureSnapshot snapshot, CancellationToken cancellationToken)
    {
        var session = await EnsureLocalSessionAsync(cancellationToken);
        if (session is null || snapshot.TotalLengthBytes == 0) return string.Empty;
        await _localPreviewLock.WaitAsync(cancellationToken);
        try
        {
            var bytesPerSecond = Math.Max(snapshot.Format.AverageBytesPerSecond,
                snapshot.Format.SampleRate * Math.Max(1, snapshot.Format.BlockAlign));
            var blockAlign = Math.Max(1, snapshot.Format.BlockAlign);
            var totalBytes = snapshot.TotalLengthBytes - snapshot.TotalLengthBytes % blockAlign;
            var sliceLimitBytes = (long)Math.Round(bytesPerSecond * FinalFullWindowMilliseconds / 1_000d);
            sliceLimitBytes -= sliceLimitBytes % blockAlign;

            if (totalBytes <= sliceLimitBytes)
            {
                var fullWav = AudioCapture.ToWhisperWave(snapshot, 0, checked((int)totalBytes));
                if (!AudioCapture.HasSpeechEnergy(fullWav))
                {
                    LogDiagnostic($"finish provider=whisper skipped=no_speech_energy bytes={fullWav.Length}");
                    return string.Empty;
                }
                return DictationTextProcessor.RemoveAsrArtifacts(await session.TranscribeFinalAsync(fullWav, cancellationToken));
            }

            var sliceStepBytes = (long)Math.Round(bytesPerSecond * FinalTailSliceMilliseconds / 1_000d);
            sliceStepBytes -= sliceStepBytes % blockAlign;
            var overlapBytes = (long)Math.Round(bytesPerSecond * 1_500d / 1_000d);
            overlapBytes -= overlapBytes % blockAlign;

            var cursor = 0L;
            var merged = string.Empty;
            while (cursor < totalBytes)
            {
                var start = Math.Max(0, cursor - (cursor == 0 ? 0 : overlapBytes));
                start -= start % blockAlign;
                var end = Math.Min(totalBytes, cursor + sliceStepBytes);
                end -= end % blockAlign;
                var wav = AudioCapture.ToWhisperWave(snapshot, checked((int)start), checked((int)end));
                if (AudioCapture.HasSpeechEnergy(wav))
                {
                    var chunk = await session.TranscribeFinalAsync(wav, cancellationToken);
                    if (!string.IsNullOrWhiteSpace(chunk))
                        merged = MergeTranscriptChunks(merged, chunk);
                }
                if (end >= totalBytes) break;
                cursor = end;
            }
            return DictationTextProcessor.RemoveAsrArtifacts(merged);
        }
        finally
        {
            _localPreviewLock.Release();
        }
    }

    private static string CombineCommittedAndTail(string committed, string tail)
    {
        if (string.IsNullOrWhiteSpace(committed)) return tail.Trim();
        if (string.IsNullOrWhiteSpace(tail)) return committed.Trim();
        return MergeTranscriptChunks(committed, tail);
    }

    private static string MergeTranscriptChunks(string existing, string incoming)
    {
        if (RustCore.TryInvoke<string>(new { operation = "merge_transcript", original = existing, text = incoming }, out var native))
            return native;

        var currentWords = existing.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
        var newWords = incoming.Split((char[]?)null, StringSplitOptions.RemoveEmptyEntries);
        if (currentWords.Length == 0) return string.Join(" ", newWords);
        if (newWords.Length == 0) return existing;

        var maxOverlap = Math.Min(24, Math.Min(currentWords.Length, newWords.Length));
        var overlap = 0;
        for (var count = maxOverlap; count >= 1; count--)
        {
            var matches = 0;
            var comparable = 0;
            for (var index = 0; index < count; index++)
            {
                var left = NormalizeTranscriptWord(currentWords[currentWords.Length - count + index]);
                var right = NormalizeTranscriptWord(newWords[index]);
                if (left.Length == 0 || right.Length == 0) continue;
                comparable++;
                if (left == right) matches++;
            }
            var required = count == 1 ? 1 : Math.Max(2, (int)Math.Ceiling(count * 0.7));
            if (comparable > 0 && matches >= required && (count > 1 || NormalizeTranscriptWord(newWords[0]).Length >= 5))
            {
                overlap = count;
                break;
            }
        }

        var remainder = newWords.Skip(overlap);
        var suffix = string.Join(" ", remainder);
        return string.IsNullOrWhiteSpace(suffix) ? existing : $"{existing.TrimEnd()} {suffix}";
    }

    private static string NormalizeTranscriptWord(string word) =>
        new(word.Where(char.IsLetterOrDigit).Select(char.ToLowerInvariant).ToArray());

    private async Task WaitForPreviewAsync()
    {
        if (_localPreviewTask is null) return;
        try { await _localPreviewTask; }
        catch (OperationCanceledException) { }
        catch (Exception error) when (error is InvalidOperationException or HttpRequestException or JsonException)
        {
            LogDiagnostic($"preview_failed provider={_activeTranscriptionProvider} type={error.GetType().Name}");
        }
    }

    private async Task CleanupCancelledCaptureAsync()
    {
        try
        {
            await _audio.StopAsSnapshotAsync(0, 0);
            await WaitForPreviewAsync();
        }
        finally
        {
            await CleanupLocalSessionAsync();
        }
    }

    private async Task CleanupLocalSessionAsync()
    {
        _localPreviewCancellation?.Cancel();
        _localPreviewCancellation?.Dispose();
        _localPreviewCancellation = null;
        _localPreviewTask = null;
        if (_localSessionTask is not null)
        {
            try
            {
                _localWhisperSession ??= await _localSessionTask;
            }
            catch { }
            _localSessionTask = null;
        }
        _localWhisperSession = null;
    }

    public async Task<SyncSummary> SyncPendingAsync(bool reportStatus = true)
    {
        if (_syncShutdown.IsCancellationRequested || !await _syncLock.WaitAsync(0)) return SyncSummary.NotRun;
        var cancellationToken = _syncShutdown.Token;
        void ReportStatus(string message)
        {
            if (reportStatus && !IsRecording && !_isFinishing && !cancellationToken.IsCancellationRequested)
                _status(message);
        }

        var uploaded = 0;
        var pulledCount = 0;
        try
        {
            var server = (await GetSyncServerUrlAsync())?.Trim();
            if (string.IsNullOrWhiteSpace(server)) return SyncSummary.NotConfigured;
            if (!IsValidFlowHubBaseUrl(server))
            {
                ReportStatus("URL de FlowHub no válida.");
                return new SyncSummary(0, 0, "URL no válida");
            }

            await _outbox.EnsureSyncSnapshotAsync();
            var token = FlowHubToken;
            if (!await RegisterDeviceAsync(server, token, cancellationToken))
            {
                ReportStatus("FlowHub no disponible o token inválido.");
                return new SyncSummary(0, 0, "Registro rechazado");
            }

            var pending = await _outbox.PendingAsync();
            var pendingMeetingIds = pending.Where(item => item.Entity.Equals("meetings", StringComparison.OrdinalIgnoreCase))
                .Select(item => item.EntityId).ToHashSet(StringComparer.Ordinal);
            var acknowledged = new HashSet<string>(StringComparer.Ordinal);
            if (pending.Count > 0)
            {
                var operations = pending.Select(item => new
                {
                    eventId = item.EventId,
                    entity = item.Entity,
                    entityId = item.EntityId,
                    operation = item.Operation,
                    payload = JsonDocument.Parse(item.PayloadJson).RootElement.Clone()
                }).ToArray();
                var native = await RustCore.EngineAsync<JsonElement>(new { operation = "hub_push", serverUrl = server, token, push = new { deviceId = DeviceId, operations } }, null, cancellationToken);
                if (native.Available)
                {
                    if (native.Error is not null) return new SyncSummary(0, 0, $"FlowHub: {native.Error} ({native.Status})");
                    acknowledged = ReadAcknowledgedEventIds(native.Value.GetRawText());
                }
                else
                {
                using var request = new HttpRequestMessage(HttpMethod.Post, $"{server.TrimEnd('/')}/v1/sync/push");
                request.Content = JsonContent.Create(new { deviceId = DeviceId, operations });
                AddAuthorization(request, token);
                using var response = await _syncHttp.SendAsync(request, cancellationToken);
                var body = await response.Content.ReadAsStringAsync(cancellationToken);
                if (!response.IsSuccessStatusCode)
                {
                    ReportStatus($"Sync pendiente ({(int)response.StatusCode}); la cola local se conserva.");
                    return new SyncSummary(0, 0, $"HTTP {(int)response.StatusCode}");
                }

                acknowledged = ReadAcknowledgedEventIds(body);
                }
                acknowledged.IntersectWith(pending.Select(item => item.EventId));
                if (acknowledged.Count == 0)
                {
                    ReportStatus("FlowHub no confirmó las operaciones; la cola se conserva.");
                    return new SyncSummary(0, 0, "Confirmación vacía");
                }
                await _outbox.RemoveAsync(acknowledged);
                uploaded = acknowledged.Count;
            }

            // Primero se publica el registro y después el binario: el endpoint
            // de audio exige que exista la reunión en FlowHub. La marca local
            // solo pasa a sincronizada cuando ambos recursos están confirmados.
            var syncErrors = new List<string>();
            foreach (var meeting in (await _outbox.GetMeetingsWithAudioAsync(50))
                .Where(item => pendingMeetingIds.Contains(item.Id) || !item.IsSynced))
            {
                var audio = await UploadMeetingAudioAsync(server, meeting, token, cancellationToken);
                if (audio is not null)
                {
                    syncErrors.Add($"Audio de «{meeting.Title}»: {audio}");
                    continue;
                }
                await _outbox.MarkMeetingSyncedAsync(meeting.Id);
            }
            foreach (var meetingId in pending.Where(item => item.Entity == "meetings" && acknowledged.Contains(item.EventId)).Select(item => item.EntityId).Distinct())
            {
                var meeting = await _outbox.GetMeetingAsync(meetingId);
                if (meeting is null || string.IsNullOrWhiteSpace(meeting.AudioPath))
                    await _outbox.MarkMeetingSyncedAsync(meetingId);
            }

            (int Count, long ServerSequence, string? Error) pulled;
            try
            {
                pulled = await PullAsync(server, token, cancellationToken);
            }
            catch (Exception error) when (!cancellationToken.IsCancellationRequested)
            {
                pulled = (0, 0, error.Message);
            }
            pulledCount = pulled.Count;
            if (pulled.Error is not null)
                syncErrors.Add($"Recepción pendiente: {pulled.Error}");

            if (syncErrors.Count > 0)
            {
                var firstError = syncErrors[0];
                if (syncErrors.Count > 1)
                    firstError += $" (y {syncErrors.Count - 1} error(es) más)";
                ReportStatus($"Sincronización parcial: {firstError}");
                return new SyncSummary(uploaded, pulled.Count, string.Join(Environment.NewLine, syncErrors));
            }
            ReportStatus(uploaded > 0 || pulled.Count > 0
                ? "Flow sincronizado entre dispositivos."
                : "FlowHub conectado; no hay cambios pendientes.");
            return new SyncSummary(uploaded, pulled.Count);
        }
        catch (HttpRequestException error)
        {
            ReportStatus("FlowHub no disponible; el dictado sigue guardado localmente.");
            return new SyncSummary(uploaded, pulledCount, error.Message);
        }
        catch (Exception error)
        {
            ReportStatus("No se pudo completar la sincronización.");
            return new SyncSummary(uploaded, pulledCount, error.Message);
        }
        finally { _syncLock.Release(); }
    }

    public async Task<string?> GetSyncServerUrlAsync() =>
        await _outbox.GetSettingAsync(ServerUrlSetting) ?? Environment.GetEnvironmentVariable("FLOW_SERVER");

    public bool HasFlowHubToken => !string.IsNullOrWhiteSpace(FlowHubToken);

    public async Task SaveSyncSettingsAsync(string? serverUrl, string? token)
    {
        var normalized = serverUrl?.Trim();
        if (string.IsNullOrWhiteSpace(normalized))
            await _outbox.RemoveSettingAsync(ServerUrlSetting);
        else if (!IsValidFlowHubBaseUrl(normalized))
            throw new ArgumentException("La URL de FlowHub debe usar HTTPS o HTTP local/Tailscale, sin credenciales, consulta ni fragmento.", nameof(serverUrl));
        else
            await _outbox.SetSettingAsync(ServerUrlSetting, normalized.TrimEnd('/'));

        var normalizedToken = token?.Trim();
        if (!string.IsNullOrWhiteSpace(normalizedToken) && normalizedToken.All(character => character == '●'))
            return;
        if (!string.IsNullOrWhiteSpace(normalizedToken))
            CredentialStore.Write("Flow/FlowHubAppToken", normalizedToken);
    }

    private static bool IsValidFlowHubBaseUrl(string? value)
    {
        if (!Uri.TryCreate(value, UriKind.Absolute, out var uri) ||
            !string.IsNullOrEmpty(uri.UserInfo) ||
            !string.IsNullOrEmpty(uri.Query) ||
            !string.IsNullOrEmpty(uri.Fragment) ||
            uri.OriginalString.Contains('?') ||
            uri.OriginalString.Contains('#'))
            return false;

        if (uri.Scheme.Equals("https", StringComparison.OrdinalIgnoreCase))
            return true;
        if (!uri.Scheme.Equals("http", StringComparison.OrdinalIgnoreCase))
            return false;

        var host = uri.Host;
        if (host.Equals("localhost", StringComparison.OrdinalIgnoreCase) ||
            host.Equals("127.0.0.1", StringComparison.Ordinal) ||
            host.Equals("[::1]", StringComparison.Ordinal))
            return true;

        if (!System.Net.IPAddress.TryParse(host, out var address))
            return false;
        var octets = address.GetAddressBytes();
        return octets.Length == 4 && octets[0] == 100 && octets[1] is >= 64 and <= 127;
    }

    private async Task<bool> RegisterDeviceAsync(string server, string? token, CancellationToken cancellationToken)
    {
        var native = await RustCore.EngineAsync<JsonElement>(new { operation = "hub_register", serverUrl = server, token, device = new
        {
            deviceId = DeviceId, name = "MSI Pablo", platform = "windows",
            version = typeof(FlowClient).Assembly.GetName().Version?.ToString() ?? "unknown"
        } }, null, cancellationToken);
        if (native.Available) return native.Error is null;
        using var request = new HttpRequestMessage(HttpMethod.Post, $"{server.TrimEnd('/')}/v1/devices");
        request.Content = JsonContent.Create(new
        {
            deviceId = DeviceId,
            name = "MSI Pablo",
            platform = "windows",
            version = typeof(FlowClient).Assembly.GetName().Version?.ToString() ?? "unknown"
        });
        AddAuthorization(request, token);
        using var response = await _syncHttp.SendAsync(request, cancellationToken);
        return response.IsSuccessStatusCode;
    }

    private async Task<(int Count, long ServerSequence, string? Error)> PullAsync(string server, string? token, CancellationToken cancellationToken)
    {
        var sequence = await _outbox.GetServerSequenceAsync();
        var native = await RustCore.EngineAsync<JsonElement>(new { operation = "hub_pull", serverUrl = server, token, after = sequence, limit = 500 }, null, cancellationToken);
        if (native.Available)
        {
            if (native.Error is not null) return (0, sequence, $"FlowHub: {native.Error} ({native.Status})");
            if (RustCore.TryInvoke<long>(new { operation = "store_apply", database = _outbox.DatabasePath, layout = "windows", events = native.Value }, out var rustCursor, strict: true))
                return (native.Value.GetArrayLength(), rustCursor, null);
            // Old native DLL: do not advance the cursor without applying its events.
            return (0, sequence, "Biblioteca Rust incompatible.");
        }
        using var request = new HttpRequestMessage(HttpMethod.Get, $"{server.TrimEnd('/')}/v1/sync/pull?after={sequence}&limit=500");
        AddAuthorization(request, token);
        using var response = await _syncHttp.SendAsync(request, cancellationToken);
        var body = await response.Content.ReadAsStringAsync(cancellationToken);
        if (!response.IsSuccessStatusCode) return (0, sequence, $"HTTP {(int)response.StatusCode}");

        using var document = JsonDocument.Parse(body);
        if (document.RootElement.ValueKind != JsonValueKind.Array) return (0, sequence, "Respuesta de pull no válida");
        if (RustCore.TryInvoke<long>(new { operation = "store_apply", database = _outbox.DatabasePath, layout = "windows", events = document.RootElement }, out var rustSequence, strict: true))
            return (document.RootElement.GetArrayLength(), rustSequence, null);
        var newest = sequence;
        var applied = 0;
        foreach (var item in document.RootElement.EnumerateArray())
        {
            if (!item.TryGetProperty("serverSeq", out var sequenceProperty) || !sequenceProperty.TryGetInt64(out var eventSequence))
                return (applied, sequence, "Evento sin serverSeq");
            var entity = item.TryGetProperty("entity", out var entityProperty) ? entityProperty.GetString() ?? string.Empty : string.Empty;
            var operation = item.TryGetProperty("operation", out var operationProperty) ? operationProperty.GetString() ?? string.Empty : string.Empty;
            JsonElement payload;
            if (item.TryGetProperty("payload", out var payloadProperty))
            {
                payload = payloadProperty.Clone();
            }
            else
            {
                using var emptyPayload = JsonDocument.Parse("{}");
                payload = emptyPayload.RootElement.Clone();
            }
            await _outbox.ApplyRemoteEventAsync(entity, operation, payload);
            newest = Math.Max(newest, eventSequence);
            applied++;
        }
        if (newest > sequence) await _outbox.SetServerSequenceAsync(newest);
        return (applied, newest, null);
    }

    private static HashSet<string> ReadAcknowledgedEventIds(string body)
    {
        using var document = JsonDocument.Parse(body);
        if (!document.RootElement.TryGetProperty("acknowledgedEventIds", out var ids) || ids.ValueKind != JsonValueKind.Array)
            return [];
        return ids.EnumerateArray()
            .Where(item => item.ValueKind == JsonValueKind.String)
            .Select(item => item.GetString())
            .Where(item => !string.IsNullOrWhiteSpace(item))
            .Select(item => item!)
            .ToHashSet(StringComparer.Ordinal);
    }

    private static void AddAuthorization(HttpRequestMessage request, string? token)
    {
        if (!string.IsNullOrWhiteSpace(token))
            request.Headers.Authorization = new AuthenticationHeaderValue("Bearer", token);
    }

    private async Task<string?> UploadMeetingAudioAsync(string server, MeetingHistoryItem meeting, string? token, CancellationToken cancellationToken)
    {
        if (string.IsNullOrWhiteSpace(meeting.AudioPath)) return null;
        if (!File.Exists(meeting.AudioPath)) return "Falta el archivo local de audio de la reunión.";
        try
        {
            var native = await RustCore.EngineAsync<JsonElement>(new { operation = "hub_audio", serverUrl = server, token, meetingId = meeting.Id, audioPath = meeting.AudioPath, fileName = meeting.AudioFileName ?? Path.GetFileName(meeting.AudioPath), sha256 = meeting.AudioSha256 }, null, cancellationToken);
            if (native.Available) return native.Error is null ? null : $"FlowHub: {native.Error} ({native.Status})";
            using var request = new HttpRequestMessage(HttpMethod.Post, $"{server.TrimEnd('/')}/v1/meetings/{Uri.EscapeDataString(meeting.Id)}/audio?filename={Uri.EscapeDataString(meeting.AudioFileName ?? Path.GetFileName(meeting.AudioPath))}");
            var content = new StreamContent(File.OpenRead(meeting.AudioPath));
            content.Headers.ContentType = new MediaTypeHeaderValue(ContentType(Path.GetExtension(meeting.AudioPath)));
            request.Content = content;
            if (!string.IsNullOrWhiteSpace(meeting.AudioSha256)) request.Headers.Add("X-Flow-SHA256", meeting.AudioSha256);
            AddAuthorization(request, token);
            using var response = await _syncHttp.SendAsync(request, cancellationToken);
            if (response.IsSuccessStatusCode) return null;
            return $"HTTP {(int)response.StatusCode}";
        }
        catch (Exception error) when (!cancellationToken.IsCancellationRequested) { return error.Message; }
    }

    private static string ContentType(string extension) => extension.ToLowerInvariant() switch
    {
        ".mp3" => "audio/mpeg", ".m4a" => "audio/mp4", ".ogg" => "audio/ogg", ".flac" => "audio/flac", _ => "audio/wav"
    };

    private string? FlowHubToken =>
        CredentialStore.Read("Flow/FlowHubAppToken") ?? Environment.GetEnvironmentVariable("FLOW_HUB_APP_TOKEN");

    private string DeviceId => Environment.GetEnvironmentVariable("FLOW_DEVICE_ID") ?? "msi-pablo";

    public async ValueTask DisposeAsync()
    {
        _syncShutdown.Cancel();
        _localPreviewCancellation?.Cancel();
        if (_captureCleanupTask is { IsCompleted: false })
        {
            try { await _captureCleanupTask; }
            catch { }
        }
        else if (IsRecording)
        {
            try
            {
                await _audio.StopAsSnapshotAsync(0, 0);
            }
            catch { }
        }
        if (_localPreviewTask is not null)
        {
            try { await _localPreviewTask; }
            catch { }
        }
        await CleanupLocalSessionAsync();
        _cachedWhisperSession?.Dispose();
        _cachedWhisperSession = null;
        _whisperCacheLock.Dispose();
        _audio.Dispose();
        await _syncLock.WaitAsync();
        _syncHttp.Dispose();
        _syncLock.Dispose();
        _syncShutdown.Dispose();
        _localPreviewLock.Dispose();
        _localCorrector.Dispose();
    }
}

public enum DictationOutcome { NoText, Saved, Pasted, Pending }

public sealed record SyncSummary(int Uploaded, int Pulled, string? Error = null)
{
    public static SyncSummary NotConfigured { get; } = new(0, 0);
    public static SyncSummary NotRun { get; } = new(0, 0);
}

internal static class JsonDefaults
{
    public static readonly JsonSerializerOptions Options = new(JsonSerializerDefaults.Web);
}
