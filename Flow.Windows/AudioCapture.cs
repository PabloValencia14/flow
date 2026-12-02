using System.IO;
using NAudio.CoreAudioApi;
using NAudio.Wave;
using NAudio.Wave.SampleProviders;

namespace Flow.Windows;

public sealed record AudioDeviceInfo(string Id, string Name, bool IsDefault);
public sealed record AudioCaptureSnapshot(byte[] Raw, WaveFormat Format, long TotalLengthBytes, long StartByteOffset);

public sealed class AudioCapture : IDisposable
{
    private const int AutomaticNoPacketTimeoutMilliseconds = 1_200;
    private static readonly TimeSpan StopTimeout = TimeSpan.FromSeconds(3);

    private CaptureSession? _session;
    private string _inputDeviceName;
    private readonly MemoryStream _audio = new();
    private readonly object _audioLock = new();
    private readonly SemaphoreSlim _lifecycleGate = new(1, 1);
    private readonly HashSet<string> _attemptedDeviceIds = new(StringComparer.OrdinalIgnoreCase);
    private List<string> _automaticCandidateDeviceIds = [];
    private WaveFormat? _lastFormat;
    private CancellationTokenSource? _recoveryCancellation;
    private Task? _recoveryTask;
    private string? _requestedDeviceId;
    private string? _observedDefaultDeviceId;
    private string? _workingAutomaticDeviceId;
    private string? _lastCaptureError;
    private long _captureGeneration;
    private long _receivedBytes;
    private bool _automaticDevice;
    private bool _started;
    private bool _captureRequested;
    private bool _disposed;

    public event Action<float>? LevelChanged;
    public event Action<string>? CaptureStatusChanged;

    public string InputDeviceName
    {
        get { lock (_audioLock) return _inputDeviceName; }
    }

    public AudioCapture(string? deviceId = null)
    {
        _inputDeviceName = "Micrófono predeterminado";
        SetupDevice(deviceId);
    }

    public static List<AudioDeviceInfo> GetInputDevices()
    {
        var devices = new List<AudioDeviceInfo>();
        try
        {
            using var enumerator = new MMDeviceEnumerator();
            MMDevice? defaultDevice = null;
            try
            {
                try
                {
                    defaultDevice = enumerator.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Communications);
                }
                catch
                {
                    try { defaultDevice = enumerator.GetDefaultAudioEndpoint(DataFlow.Capture, Role.Console); }
                    catch { }
                }

                var endpoints = enumerator.EnumerateAudioEndPoints(DataFlow.Capture, DeviceState.Active);
                foreach (var endpoint in endpoints)
                {
                    try
                    {
                        var isDefault = defaultDevice != null && endpoint.ID == defaultDevice.ID;
                        devices.Add(new AudioDeviceInfo(endpoint.ID, endpoint.FriendlyName, isDefault));
                    }
                    finally
                    {
                        endpoint.Dispose();
                    }
                }
            }
            finally
            {
                defaultDevice?.Dispose();
            }
        }
        catch
        {
            // Fallback if core audio enumeration encounters restrictions
        }
        return devices;
    }

    public void ChangeDevice(string? deviceId)
    {
        _lifecycleGate.Wait();
        try
        {
            ThrowIfDisposed();
            bool wasRecording;
            lock (_audioLock)
                wasRecording = _captureRequested;
            CancelRecoveryMonitor();

            var oldSession = _session;
            if (!wasRecording)
            {
                lock (_audioLock)
                {
                    _captureRequested = false;
                    _started = false;
                }
            }

            if (oldSession is not null)
                oldSession.Dispose();

            lock (_audioLock)
            {
                _session = null;
                _captureRequested = false;
                _started = false;
                _captureGeneration++;
                _receivedBytes = 0;
                _lastFormat = null;
                _audio.SetLength(0);
                _audio.Position = 0;
            }

            SetupDevice(deviceId);

            if (wasRecording)
                StartUnderLifecycleGate();
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private void SetupDevice(string? deviceId)
    {
        _automaticDevice = string.IsNullOrWhiteSpace(deviceId);
        _requestedDeviceId = _automaticDevice ? null : deviceId;
        lock (_audioLock)
        {
            _observedDefaultDeviceId = null;
            _workingAutomaticDeviceId = null;
        }
        _automaticCandidateDeviceIds = _automaticDevice
            ? GetAutomaticCandidateDeviceIds()
            : [_requestedDeviceId!];
        _lastCaptureError = null;

        if (_automaticDevice)
        {
            foreach (var candidateId in _automaticCandidateDeviceIds)
            {
                try
                {
                    SetOpenedSession(OpenSession(candidateId));
                    return;
                }
                catch (Exception error)
                {
                    _lastCaptureError = error.Message;
                }
            }

            lock (_audioLock)
                _inputDeviceName = "Micrófono automático (sin endpoint disponible)";
            return;
        }

        try
        {
            SetOpenedSession(OpenSession(_requestedDeviceId!));
        }
        catch (Exception error)
        {
            _lastCaptureError = error.Message;
            lock (_audioLock)
                _inputDeviceName = "Micrófono seleccionado (no disponible)";
        }
    }

    private static List<string> GetAutomaticCandidateDeviceIds()
        => GetInputDevices()
            .OrderByDescending(device => device.IsDefault)
            .ThenBy(device => device.Name.Contains("virtual", StringComparison.OrdinalIgnoreCase))
            .ThenBy(device => device.Id, StringComparer.OrdinalIgnoreCase)
            .ThenBy(device => device.Id, StringComparer.Ordinal)
            .Select(device => device.Id)
            .Distinct(StringComparer.OrdinalIgnoreCase)
            .ToList();

    private List<string> GetPreferredAutomaticCandidates()
    {
        var candidates = GetAutomaticCandidateDeviceIds();
        lock (_audioLock)
        {
            var defaultId = candidates.FirstOrDefault();
            if (!string.Equals(defaultId, _observedDefaultDeviceId, StringComparison.OrdinalIgnoreCase))
                _workingAutomaticDeviceId = null;
            _observedDefaultDeviceId = defaultId;

            var preferredIndex = candidates.FindIndex(id =>
                string.Equals(id, _workingAutomaticDeviceId, StringComparison.OrdinalIgnoreCase));
            if (preferredIndex > 0)
            {
                var preferred = candidates[preferredIndex];
                candidates.RemoveAt(preferredIndex);
                candidates.Insert(0, preferred);
            }
        }
        return candidates;
    }

    private CaptureSession OpenSession(string deviceId)
    {
        using var enumerator = new MMDeviceEnumerator();
        var device = enumerator.GetDevice(deviceId);
        WasapiCapture? capture = null;
        try
        {
            capture = new WasapiCapture(device, useEventSync: false, audioBufferMillisecondsLength: 80);
            CaptureSession? session = null;
            EventHandler<WaveInEventArgs> dataHandler = (_, args) =>
            {
                if (session is not null)
                    OnDataAvailable(session, args);
            };
            EventHandler<StoppedEventArgs> stoppedHandler = (_, args) =>
            {
                if (session is not null)
                    OnRecordingStopped(session, args);
            };
            session = new CaptureSession(deviceId, device.FriendlyName, device, capture, dataHandler, stoppedHandler);
            capture.DataAvailable += dataHandler;
            capture.RecordingStopped += stoppedHandler;
            return session;
        }
        catch
        {
            capture?.Dispose();
            device.Dispose();
            throw;
        }
    }

    private void SetOpenedSession(CaptureSession session)
    {
        lock (_audioLock)
        {
            _session = session;
            _inputDeviceName = session.DeviceName;
            _lastFormat = session.Capture.WaveFormat;
        }
    }

    public void Start()
    {
        _lifecycleGate.Wait();
        try
        {
            ThrowIfDisposed();
            StartUnderLifecycleGate();
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private void StartUnderLifecycleGate()
    {
        lock (_audioLock)
        {
            if (_captureRequested)
                return;

            _audio.SetLength(0);
            _audio.Position = 0;
            _receivedBytes = 0;
            _lastFormat = _session?.Capture.WaveFormat;
            _captureRequested = true;
            _started = false;
        }

        _attemptedDeviceIds.Clear();
        _lastCaptureError = null;
        var activeDeviceIds = GetPreferredAutomaticCandidates();
        _automaticDevice = UseAutomaticDevice(_requestedDeviceId, activeDeviceIds);
        _automaticCandidateDeviceIds = _automaticDevice ? activeDeviceIds : [_requestedDeviceId!];

        if (_automaticDevice && _session is not null && _automaticCandidateDeviceIds.Count == 0)
            _automaticCandidateDeviceIds.Add(_session.DeviceId);

        if (_session is not null && _automaticCandidateDeviceIds.Count > 0 &&
            !string.Equals(_session.DeviceId, _automaticCandidateDeviceIds[0], StringComparison.OrdinalIgnoreCase))
        {
            var staleSession = _session;
            lock (_audioLock)
            {
                _session = null;
                _captureGeneration++;
            }
            staleSession.Dispose();
        }

        foreach (var candidateId in _automaticCandidateDeviceIds)
        {
            if (!TryStartDevice(candidateId, out var error))
            {
                if (error is not null)
                    _lastCaptureError = error.Message;
                continue;
            }

            BeginRecoveryMonitor();
            return;
        }

        lock (_audioLock)
        {
            _captureRequested = false;
            _started = false;
        }

        var detail = string.IsNullOrWhiteSpace(_lastCaptureError) ? string.Empty : $" Detalle: {_lastCaptureError}";
        var message = _automaticDevice
            ? $"No se pudo iniciar la captura con ningún endpoint de micrófono activo.{detail}"
            : $"No se pudo iniciar el micrófono seleccionado «{_inputDeviceName}».{detail}";
        throw new InvalidOperationException(message);
    }

    internal static bool UseAutomaticDevice(string? requestedDeviceId, IReadOnlyList<string> activeDeviceIds)
        => requestedDeviceId is null ||
            (activeDeviceIds.Count > 0 && !activeDeviceIds.Contains(requestedDeviceId, StringComparer.OrdinalIgnoreCase));

    private bool TryStartDevice(string deviceId, out Exception? error)
    {
        error = null;
        if (!_attemptedDeviceIds.Add(deviceId))
            return false;

        CaptureSession session;
        if (_session is not null && string.Equals(_session.DeviceId, deviceId, StringComparison.OrdinalIgnoreCase))
        {
            session = _session;
        }
        else
        {
            try
            {
                session = OpenSession(deviceId);
            }
            catch (Exception openError)
            {
                error = openError;
                return false;
            }
        }

        return TryStartSession(session, out error);
    }

    private bool TryStartSession(CaptureSession session, out Exception? error)
    {
        error = null;
        PrepareSessionForStart(session);
        try
        {
            session.Capture.StartRecording();
            return true;
        }
        catch (Exception startError)
        {
            error = startError;
            lock (_audioLock)
            {
                if (ReferenceEquals(_session, session))
                {
                    _started = false;
                    _session = null;
                    _captureGeneration++;
                }
            }
            session.Dispose();
            return false;
        }
    }

    private void PrepareSessionForStart(CaptureSession session)
    {
        lock (_audioLock)
        {
            _session = session;
            _inputDeviceName = session.DeviceName;
            _lastFormat = session.Capture.WaveFormat;
            _captureGeneration++;
            _captureRequested = true;
            _started = true;
            session.ResetStoppedSignal();
        }
    }

    private void BeginRecoveryMonitor()
    {
        if (!_automaticDevice || _session is null)
            return;

        var cancellation = new CancellationTokenSource();
        _recoveryCancellation = cancellation;
        var generation = _captureGeneration;
        _recoveryTask = Task.Run(() => MonitorInitialPacketsAsync(generation, cancellation.Token));
    }

    private async Task MonitorInitialPacketsAsync(long generation, CancellationToken cancellationToken)
    {
        try
        {
            while (true)
            {
                await Task.Delay(AutomaticNoPacketTimeoutMilliseconds, cancellationToken).ConfigureAwait(false);
                await _lifecycleGate.WaitAsync(cancellationToken).ConfigureAwait(false);
                RecoveryOutcome outcome;
                try
                {
                    if (!IsRecoveryPending(generation))
                        return;
                    if (HasCapturedBytes())
                        return;

                    outcome = await RecoverAutomaticCaptureAsync(cancellationToken).ConfigureAwait(false);
                    if (outcome != RecoveryOutcome.StartedAnotherEndpoint)
                        return;
                    generation = _captureGeneration;
                }
                finally
                {
                    _lifecycleGate.Release();
                }
            }
        }
        catch (OperationCanceledException) when (cancellationToken.IsCancellationRequested)
        {
        }
        catch (Exception error)
        {
            if (cancellationToken.IsCancellationRequested)
                return;
            await _lifecycleGate.WaitAsync().ConfigureAwait(false);
            try
            {
                if (IsRecoveryPending(generation) && !HasCapturedBytes())
                    SetCaptureUnavailable($"Falló la recuperación del micrófono automático: {error.Message}");
            }
            finally
            {
                _lifecycleGate.Release();
            }
        }
    }

    private bool IsRecoveryPending(long generation)
    {
        lock (_audioLock)
            return !_disposed && _automaticDevice && _captureRequested && _captureGeneration == generation;
    }

    private bool HasCapturedBytes()
    {
        // WASAPI can deliver zero-valued silent frames with a positive byte count.
        // Health is based on packet bytes, never on peak or speech energy.
        lock (_audioLock)
            return _receivedBytes > 0;
    }

    private async Task<RecoveryOutcome> RecoverAutomaticCaptureAsync(CancellationToken cancellationToken)
    {
        var previous = _session;
        if (previous is not null)
        {
            bool wasStarted;
            lock (_audioLock)
                wasStarted = _started;
            if (wasStarted)
            {
                try { previous.Capture.StopRecording(); }
                catch { }
            }

            try
            {
                await previous.StoppedSignal.Task.WaitAsync(StopTimeout, cancellationToken).ConfigureAwait(false);
            }
            catch (TimeoutException)
            {
                InvalidateAndDisposeInBackground(previous);
                SetCaptureUnavailable("El endpoint automático no respondió al detener WASAPI; no se cambió a otro dispositivo.");
                return RecoveryOutcome.Finished;
            }

            if (HasCapturedBytes())
            {
                if (TryRestartSession(previous, out var restartError))
                {
                    RaiseCaptureStatus("El micrófono automático entregó sus primeros paquetes al cerrar WASAPI; se mantuvo el mismo dispositivo.");
                    return RecoveryOutcome.Finished;
                }

                SetCaptureUnavailable($"El micrófono entregó audio tarde y no pudo reanudarse; se conservó el formato de esos datos. {restartError?.Message}");
                return RecoveryOutcome.Finished;
            }

            lock (_audioLock)
            {
                if (ReferenceEquals(_session, previous))
                {
                    _session = null;
                    _started = false;
                    _captureGeneration++;
                }
            }
            previous.Dispose();
        }

        foreach (var candidateId in _automaticCandidateDeviceIds)
        {
            if (_attemptedDeviceIds.Contains(candidateId))
                continue;

            var previousName = _inputDeviceName;
            if (TryStartDevice(candidateId, out var error))
            {
                RaiseCaptureStatus($"«{previousName}» no entregó paquetes; se cambió al micrófono «{_inputDeviceName}».");
                return RecoveryOutcome.StartedAnotherEndpoint;
            }

            if (error is not null)
                _lastCaptureError = error.Message;
        }

        var detail = string.IsNullOrWhiteSpace(_lastCaptureError) ? string.Empty : $" Detalle: {_lastCaptureError}";
        SetCaptureUnavailable($"El micrófono automático no entregó paquetes y fallaron los demás endpoints activos.{detail}");
        return RecoveryOutcome.Finished;
    }

    private bool TryRestartSession(CaptureSession session, out Exception? error)
    {
        error = null;
        PrepareSessionForStart(session);
        try
        {
            session.Capture.StartRecording();
            return true;
        }
        catch (Exception restartError)
        {
            error = restartError;
            lock (_audioLock)
            {
                if (ReferenceEquals(_session, session))
                {
                    _started = false;
                    _captureRequested = false;
                    _session = null;
                    _captureGeneration++;
                }
            }
            session.Dispose();
            return false;
        }
    }

    private void InvalidateAndDisposeInBackground(CaptureSession session)
    {
        lock (_audioLock)
        {
            if (ReferenceEquals(_session, session))
            {
                _captureRequested = false;
                _started = false;
                _session = null;
                _captureGeneration++;
            }
        }
        session.DetachHandlers();
        _ = DisposeSessionSafelyAsync(session);
    }

    private void SetCaptureUnavailable(string message)
    {
        lock (_audioLock)
        {
            _captureRequested = false;
            _started = false;
        }
        RaiseCaptureStatus(message);
    }

    private void RaiseCaptureStatus(string message)
    {
        try { CaptureStatusChanged?.Invoke(message); }
        catch { }
    }

    private void CancelRecoveryMonitor()
    {
        var cancellation = _recoveryCancellation;
        var task = _recoveryTask;
        _recoveryCancellation = null;
        _recoveryTask = null;
        if (cancellation is null)
            return;
        try { cancellation.Cancel(); }
        catch (ObjectDisposedException) { }
        if (task is null || task.IsCompleted)
            cancellation.Dispose();
        else
            _ = task.ContinueWith(
                _ => cancellation.Dispose(),
                CancellationToken.None,
                TaskContinuationOptions.ExecuteSynchronously,
                TaskScheduler.Default);
    }

    private void OnDataAvailable(CaptureSession session, WaveInEventArgs args)
    {
        var accepted = false;
        lock (_audioLock)
        {
            if (_captureRequested && _started && ReferenceEquals(_session, session) && args.BytesRecorded > 0)
            {
                _audio.Write(args.Buffer, 0, args.BytesRecorded);
                _receivedBytes += args.BytesRecorded;
                if (_automaticDevice) _workingAutomaticDeviceId = session.DeviceId;
                accepted = true;
            }
        }

        if (accepted)
        {
            try { LevelChanged?.Invoke(MeasurePeak(args.Buffer, args.BytesRecorded, session.Capture.WaveFormat)); }
            catch { }
        }
    }

    private void OnRecordingStopped(CaptureSession session, StoppedEventArgs args)
    {
        lock (_audioLock)
        {
            if (ReferenceEquals(_session, session))
                _started = false;
        }
        session.StoppedSignal.TrySetResult(args);
    }

    public async Task<byte[]> StopAsWaveAsync()
    {
        var snapshot = await StopAsSnapshotAsync();
        if (snapshot.Raw.Length == 0)
            return [];

        var pcm = ConvertToPcm16(snapshot.Raw, snapshot.Format);
        if (pcm.Length == 0)
            return [];

        using var output = new MemoryStream();
        using (var writer = new WaveFileWriter(output, CreateOutputFormat(snapshot.Format)))
        {
            writer.Write(pcm, 0, pcm.Length);
        }
        var wav = output.ToArray();
        return wav.Length <= 44 ? [] : wav;
    }

    public async Task<AudioCaptureSnapshot> StopAsSnapshotAsync(long startByte = 0, long? endByte = null)
    {
        await _lifecycleGate.WaitAsync().ConfigureAwait(false);
        try
        {
            CancelRecoveryMonitor();

            CaptureSession? session;
            bool captureRequested;
            bool started;
            lock (_audioLock)
            {
                session = _session;
                captureRequested = _captureRequested;
                started = _started;
            }

            if (captureRequested && session is not null)
            {
                try
                {
                    if (started)
                        session.Capture.StopRecording();
                    await session.StoppedSignal.Task.WaitAsync(StopTimeout).ConfigureAwait(false);
                }
                catch (Exception)
                {
                    InvalidateAndDisposeInBackground(session);
                }
            }

            lock (_audioLock)
            {
                _captureRequested = false;
                _started = false;
            }

            return GetSnapshot(startByte, endByte);
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }

    private static async Task DisposeSessionSafelyAsync(CaptureSession session)
    {
        try { await Task.Run(session.Dispose).ConfigureAwait(false); }
        catch { }
    }

    public AudioCaptureSnapshot GetSnapshot(long startByte = 0, long? endByte = null)
    {
        lock (_audioLock)
        {
            var format = _lastFormat ?? new WaveFormat(16_000, 16, 1);
            var totalLength = _audio.Length;
            var start = Math.Clamp(startByte, 0, totalLength);
            var end = Math.Clamp(endByte ?? totalLength, start, totalLength);
            var count = checked((int)(end - start));
            var raw = new byte[count];
            if (count > 0)
                Buffer.BlockCopy(_audio.GetBuffer(), checked((int)start), raw, 0, count);
            return new AudioCaptureSnapshot(raw, format, totalLength, start);
        }
    }

    public static byte[] ToWhisperWave(AudioCaptureSnapshot snapshot, int startByte, int endByte)
    {
        var blockAlign = Math.Max(1, snapshot.Format.BlockAlign);
        var start = Math.Clamp(startByte, 0, snapshot.Raw.Length);
        var end = Math.Clamp(endByte, start, snapshot.Raw.Length);
        start -= start % blockAlign;
        end -= end % blockAlign;
        if (end - start < blockAlign) return [];

        // Use the existing raw buffer without cloning the selected range.
        using var sourceStream = new RawSourceWaveStream(new MemoryStream(snapshot.Raw, start, end - start, writable: false), snapshot.Format);
        ISampleProvider mono = new MonoDownmixSampleProvider(sourceStream.ToSampleProvider());
        ISampleProvider resampled = mono.WaveFormat.SampleRate == 16_000
            ? mono
            : new WdlResamplingSampleProvider(mono, 16_000);

        // Stream resampled PCM into the WAV writer. No whole-audio float list
        // or separate full-size PCM array is needed.
        using var output = new MemoryStream();
        var buffer = new float[4096];
        var pcm = new byte[buffer.Length * sizeof(short)];
        using (var writer = new WaveFileWriter(output, new WaveFormat(16_000, 16, 1)))
        {
            int read;
            while ((read = resampled.Read(buffer, 0, buffer.Length)) > 0)
            {
                for (var index = 0; index < read; index++)
                {
                    var value = (short)Math.Round(Math.Clamp(buffer[index], -1f, 1f) * short.MaxValue);
                    BitConverter.TryWriteBytes(pcm.AsSpan(index * sizeof(short), sizeof(short)), value);
                }
                writer.Write(pcm, 0, read * sizeof(short));
            }
        }
        var wav = output.ToArray();
        return wav.Length <= 44 ? [] : wav;
    }

    public static bool HasSpeechEnergy(byte[] wav)
        => TryAnalyzeWaveSpeech(wav, rangeStart: null, rangeEnd: null, out var hasSpeech) && hasSpeech;

    public static bool HasSpeechEnergyInRange(byte[] wav, TimeSpan start, TimeSpan end)
        => TryAnalyzeWaveSpeech(wav, start, end, out var hasSpeech) && hasSpeech;

    public static bool TryHasSpeechEnergyInRange(byte[] audio, TimeSpan start, TimeSpan end, out bool hasSpeech)
        => TryAnalyzeWaveSpeech(audio, start, end, out hasSpeech);

    private static bool TryAnalyzeWaveSpeech(byte[] data, TimeSpan? rangeStart, TimeSpan? rangeEnd, out bool hasSpeech)
    {
        if (RustCore.TrySpeechEnergy(data, rangeStart, rangeEnd, out hasSpeech)) return true;
        hasSpeech = false;
        if (!TryParsePcm16Wave(data, out var channels, out var sampleRate, out var dataOffset, out var dataLength))
            return false;

        var bytesPerSampleFrame = channels * sizeof(short);
        var totalSampleFrames = dataLength / bytesPerSampleFrame;
        if (totalSampleFrames <= 0)
            return true;

        var framesPerWindow = Math.Max(1, sampleRate / 50); // 20 ms windows
        var windowCount = totalSampleFrames / framesPerWindow;
        if (windowCount < 4)
            return true;

        var windowRms = new double[windowCount];
        var windowPeak = new double[windowCount];
        for (var windowIndex = 0; windowIndex < windowCount; windowIndex++)
        {
            var baseByte = dataOffset + windowIndex * framesPerWindow * bytesPerSampleFrame;
            double sumSquares = 0;
            double maxSample = 0;
            for (var sampleIndex = 0; sampleIndex < framesPerWindow; sampleIndex++)
            {
                var frameOffset = baseByte + sampleIndex * bytesPerSampleFrame;
                double frameMax = 0;
                for (var channel = 0; channel < channels; channel++)
                {
                    var sample = BitConverter.ToInt16(data, frameOffset + channel * sizeof(short));
                    var normalized = Math.Abs(sample / 32768d);
                    if (normalized > frameMax) frameMax = normalized;
                }
                sumSquares += frameMax * frameMax;
                if (frameMax > maxSample) maxSample = frameMax;
            }
            windowRms[windowIndex] = Math.Sqrt(sumSquares / framesPerWindow);
            windowPeak[windowIndex] = maxSample;
        }

        // Only treat flat, low-level constant energy as stationary room/fan noise;
        // never let speech itself raise the threshold on continuous dictations.
        var sortedRms = (double[])windowRms.Clone();
        Array.Sort(sortedRms);
        var baselineRms = sortedRms[Math.Min(sortedRms.Length - 1, Math.Max(0, (int)Math.Floor(sortedRms.Length * 0.10)))];
        const double rmsThreshold = 0.0022;
        const double peakThreshold = 0.0085;

        var startWindow = 0;
        var endWindow = windowCount - 1;
        if (rangeStart.HasValue && rangeEnd.HasValue && rangeEnd.Value > rangeStart.Value)
        {
            const double paddingMs = 250d;
            var startMs = Math.Max(0d, rangeStart.Value.TotalMilliseconds - paddingMs);
            var endMs = rangeEnd.Value.TotalMilliseconds + paddingMs;
            if (endMs - startMs < 160d)
            {
                var mid = (startMs + endMs) / 2d;
                startMs = Math.Max(0d, mid - 80d);
                endMs = startMs + 160d;
            }

            startWindow = Math.Clamp((int)Math.Floor(startMs / 20d), 0, windowCount - 1);
            endWindow = Math.Clamp((int)Math.Ceiling(endMs / 20d), startWindow, windowCount - 1);
        }

        var activeWindows = 0;
        double rangeMaxRms = 0;
        double rangeMaxPeak = 0;
        for (var i = startWindow; i <= endWindow; i++)
        {
            if (windowRms[i] > rangeMaxRms) rangeMaxRms = windowRms[i];
            if (windowPeak[i] > rangeMaxPeak) rangeMaxPeak = windowPeak[i];
            if (windowRms[i] >= rmsThreshold && windowPeak[i] >= peakThreshold)
                activeWindows++;
        }

        if (activeWindows < 3)
        {
            hasSpeech = false;
            return true;
        }

        var isStationaryFlatNoise = rangeMaxPeak < 0.022 && rangeMaxRms <= Math.Max(rmsThreshold, baselineRms * 1.30);
        hasSpeech = !isStationaryFlatNoise;
        return true;
    }

    private static bool TryParsePcm16Wave(
        byte[] data,
        out int channels,
        out int sampleRate,
        out int dataOffset,
        out int dataLength)
    {
        channels = 0;
        sampleRate = 0;
        dataOffset = 0;
        dataLength = 0;

        if (data.Length < 44 ||
            data[0] != 'R' || data[1] != 'I' || data[2] != 'F' || data[3] != 'F' ||
            data[8] != 'W' || data[9] != 'A' || data[10] != 'V' || data[11] != 'E')
        {
            return false;
        }

        var foundFmt = false;
        var foundData = false;
        var audioFormat = 0;
        var bitsPerSample = 0;
        var cursor = 12;

        while (cursor + 8 <= data.Length)
        {
            var chunkSize = BitConverter.ToInt32(data, cursor + 4);
            if (chunkSize < 0) return false;
            var payloadOffset = cursor + 8;

            if (data[cursor] == 'f' && data[cursor + 1] == 'm' && data[cursor + 2] == 't' && data[cursor + 3] == ' ')
            {
                if (payloadOffset + 16 > data.Length || chunkSize < 16) return false;
                audioFormat = BitConverter.ToUInt16(data, payloadOffset);
                channels = BitConverter.ToUInt16(data, payloadOffset + 2);
                sampleRate = BitConverter.ToInt32(data, payloadOffset + 4);
                bitsPerSample = BitConverter.ToUInt16(data, payloadOffset + 14);
                foundFmt = true;
            }
            else if (data[cursor] == 'd' && data[cursor + 1] == 'a' && data[cursor + 2] == 't' && data[cursor + 3] == 'a')
            {
                dataOffset = payloadOffset;
                dataLength = Math.Min(chunkSize, Math.Max(0, data.Length - payloadOffset));
                foundData = true;
                break;
            }

            var paddedSize = chunkSize + (chunkSize & 1);
            var next = payloadOffset + paddedSize;
            if (next <= cursor) return false;
            cursor = next;
        }

        return foundFmt &&
               foundData &&
               audioFormat == 1 &&
               channels >= 1 &&
               sampleRate >= 8_000 &&
               bitsPerSample == 16;
    }

    private static WaveFormat CreateOutputFormat(WaveFormat input)
        => new(input.SampleRate, 16, input.Channels);

    private static float MeasurePeak(byte[] buffer, int bytesRecorded, WaveFormat format)
    {
        if (format.Encoding == WaveFormatEncoding.IeeeFloat && format.BitsPerSample == 32)
        {
            var peak = 0f;
            for (var offset = 0; offset + sizeof(float) <= bytesRecorded; offset += sizeof(float))
                peak = Math.Max(peak, Math.Abs(BitConverter.ToSingle(buffer, offset)));
            return Math.Clamp(peak, 0f, 1f);
        }

        if (format.Encoding == WaveFormatEncoding.Pcm && format.BitsPerSample == 16)
        {
            var peak = 0f;
            for (var offset = 0; offset + sizeof(short) <= bytesRecorded; offset += sizeof(short))
                peak = Math.Max(peak, Math.Abs(BitConverter.ToInt16(buffer, offset) / (float)short.MaxValue));
            return Math.Clamp(peak, 0f, 1f);
        }

        return 0f;
    }

    private static byte[] ConvertToPcm16(byte[] raw, WaveFormat input)
    {
        if (input.Encoding == WaveFormatEncoding.Pcm && input.BitsPerSample == 16)
            return raw;

        if (input.Encoding != WaveFormatEncoding.IeeeFloat || input.BitsPerSample != 32)
            throw new InvalidOperationException($"Formato de micrófono no compatible: {input.Encoding}, {input.BitsPerSample} bits.");

        var sampleCount = raw.Length / sizeof(float);
        var pcm = new byte[sampleCount * sizeof(short)];
        for (var i = 0; i < sampleCount; i++)
        {
            var sample = Math.Clamp(BitConverter.ToSingle(raw, i * sizeof(float)), -1f, 1f);
            var value = (short)Math.Round(sample * short.MaxValue);
            BitConverter.TryWriteBytes(pcm.AsSpan(i * sizeof(short), sizeof(short)), value);
        }
        return pcm;
    }

    private void ThrowIfDisposed()
    {
        if (_disposed)
            throw new ObjectDisposedException(nameof(AudioCapture));
    }

    private enum RecoveryOutcome
    {
        Finished,
        StartedAnotherEndpoint
    }

    private sealed class CaptureSession(
        string deviceId,
        string deviceName,
        MMDevice device,
        WasapiCapture capture,
        EventHandler<WaveInEventArgs> dataHandler,
        EventHandler<StoppedEventArgs> stoppedHandler) : IDisposable
    {
        private int _disposed;
        private int _handlersDetached;

        public string DeviceId { get; } = deviceId;
        public string DeviceName { get; } = deviceName;
        public MMDevice Device { get; } = device;
        public WasapiCapture Capture { get; } = capture;
        public EventHandler<WaveInEventArgs> DataHandler { get; } = dataHandler;
        public EventHandler<StoppedEventArgs> StoppedHandler { get; } = stoppedHandler;
        public TaskCompletionSource<StoppedEventArgs> StoppedSignal { get; private set; } = NewStoppedSignal();

        public void ResetStoppedSignal() => StoppedSignal = NewStoppedSignal();

        public void DetachHandlers()
        {
            if (Interlocked.Exchange(ref _handlersDetached, 1) != 0)
                return;
            Capture.DataAvailable -= DataHandler;
            Capture.RecordingStopped -= StoppedHandler;
        }

        public void Dispose()
        {
            if (Interlocked.Exchange(ref _disposed, 1) != 0)
                return;
            try
            {
                Capture.Dispose();
            }
            finally
            {
                DetachHandlers();
                Device.Dispose();
            }
        }

        private static TaskCompletionSource<StoppedEventArgs> NewStoppedSignal()
            => new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    private sealed class MonoDownmixSampleProvider(ISampleProvider source) : ISampleProvider
    {
        private readonly int _channels = source.WaveFormat.Channels;
        private float[] _interleaved = [];
        public WaveFormat WaveFormat { get; } = WaveFormat.CreateIeeeFloatWaveFormat(source.WaveFormat.SampleRate, 1);

        public int Read(float[] buffer, int offset, int count)
        {
            if (_channels == 1) return source.Read(buffer, offset, count);
            var required = checked(count * _channels);
            if (_interleaved.Length < required) _interleaved = new float[required];
            var sourceRead = source.Read(_interleaved, 0, required);
            var frames = sourceRead / _channels;
            for (var frame = 0; frame < frames; frame++)
            {
                var total = 0f;
                for (var channel = 0; channel < _channels; channel++)
                    total += _interleaved[frame * _channels + channel];
                buffer[offset + frame] = total / _channels;
            }
            return frames;
        }
    }

    public void Dispose()
    {
        _lifecycleGate.Wait();
        try
        {
            if (_disposed)
                return;

            CancelRecoveryMonitor();
            CaptureSession? session;
            lock (_audioLock)
            {
                _disposed = true;
                _captureRequested = false;
                _started = false;
                _captureGeneration++;
                session = _session;
            }

            session?.Dispose();
            lock (_audioLock)
            {
                if (ReferenceEquals(_session, session))
                    _session = null;
            }
        }
        finally
        {
            _lifecycleGate.Release();
        }
    }
}
