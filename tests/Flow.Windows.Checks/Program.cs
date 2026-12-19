using System.Diagnostics;
using Flow.Windows;
using Microsoft.Data.Sqlite;

var root = Path.Combine(Path.GetTempPath(), "Flow-checks-" + Guid.NewGuid().ToString("N"));
var previousRoot = Environment.GetEnvironmentVariable("FLOW_WINDOWS_DATA_ROOT");
Environment.SetEnvironmentVariable("FLOW_WINDOWS_DATA_ROOT", root);
try
{
    var store = new LocalOutbox();
    using var db = new SqliteConnection($"Data Source={store.DatabasePath}");
    db.Open();
    var today = DateTime.Today;

    void Sql(string sql)
    {
        using var command = db.CreateCommand();
        command.CommandText = sql;
        command.ExecuteNonQuery();
    }

    void Insert(string id, DateTime localDay, int words, double seconds)
    {
        using var command = db.CreateCommand();
        command.CommandText = """
            INSERT INTO dictations_history(id, text, word_count, duration_seconds, created_at)
            VALUES($id, 'Texto de prueba', $words, $seconds, $created);
            """;
        command.Parameters.AddWithValue("$id", id);
        command.Parameters.AddWithValue("$words", words);
        command.Parameters.AddWithValue("$seconds", seconds);
        command.Parameters.AddWithValue("$created", new DateTimeOffset(localDay).ToUniversalTime().ToString("O"));
        command.ExecuteNonQuery();
    }

    void Check(bool condition, string message)
    {
        if (!condition) throw new InvalidOperationException(message);
        Console.WriteLine("PASS: " + message);
    }

    var pending = new PendingDictationStore(root);
    var testWave = Enumerable.Range(0, 64).Select(i => (byte)i).ToArray();
    var savedAudio = await pending.SaveAsync(testWave, 2.5, "test", "groq", "test-model");
    Check(pending.List().Single().Id == savedAudio.Id &&
          (await pending.ReadAsync(savedAudio.Id)).SequenceEqual(testWave),
        "El audio pendiente conserva todos los bytes y sus metadatos");
    pending.Delete(savedAudio.Id);
    Check(pending.List().Count == 0, "El audio pendiente se elimina tras recuperarlo");
    const string longSource = "El equipo revisará las propuestas durante la mañana y enviará los documentos corregidos al departamento jurídico después de la reunión.";
    Check(!DictationCoverage.PreservesCoverage(longSource, "El equipo revisará las propuestas durante la mañana.") &&
          DictationCoverage.PreservesCoverage(longSource, "El equipo revisará las propuestas durante la mañana. Y enviará los documentos corregidos al departamento jurídico después de la reunión."),
        "La corrección conserva el final del dictado");

    if (Environment.GetEnvironmentVariable("FLOW_REQUIRE_RUST") == "1")
    {
        Check(RustCore.TryInvoke<string>(new { operation = "prepare", text = "Hola eh… equipo equipo" }, out var native, strict: true) && native == "Hola equipo",
            "El núcleo Rust responde directamente; no se permite fallback");
        const string rectified = "Necesitamos doce cajas no no diez cajas. El código es AB-319.";
        var prepared = DictationTextProcessor.PrepareForCorrection(rectified);
        Check(prepared.Contains("diez cajas", StringComparison.Ordinal) &&
              !prepared.Contains("doce cajas", StringComparison.Ordinal) &&
              DictationTextProcessor.TryAcceptModelCorrection(prepared, "Necesitamos diez cajas. El código es AB-391.") is null,
            "La preparación conserva la cantidad rectificada y rechaza cambios del identificador");
        Check(RustCore.TryInvoke<string>(new
        {
            operation = "merge_transcript",
            original = "Revisa al final del día",
            text = "Al final del día y guarda la nota"
        }, out var merged, strict: true) && merged == "Revisa al final del día y guarda la nota",
            "El puente Rust une las ventanas de voz por el fragmento compartido");
        var missingKey = await RustCore.EngineAsync<string>(new { operation = "groq_transcribe" }, null, CancellationToken.None);
        Check(missingKey.Available && missingKey.Error == "missing_credential", "El puente de motores Rust responde sin acceder a la red");
        var correctionWithoutKey = await RustCore.EngineAsync<string>(
            new { operation = "groq_correct_windows_dictation" }, null, CancellationToken.None);
        Check(correctionWithoutKey.Available && correctionWithoutKey.Error == "missing_credential",
            "La corrección Groq de Windows usa el puente Rust");
        Check(RustCore.TryInvoke<string>(new { operation = "finish_prose", text = "Esto lo estoy dictando entero" }, out var prose, strict: true) &&
              prose == "Esto lo estoy dictando entero.",
            "El posprocesado de Windows puede cerrar una frase sin puntuación");
        var noOpenRouterKey = await RustCore.EngineAsync<string>(
            new { operation = "openrouter_correct", model = "openrouter/free" }, null, CancellationToken.None);
        Check(noOpenRouterKey.Available && noOpenRouterKey.Error == "missing_credential",
            "OpenRouter tiene una ruta Rust y rechaza peticiones sin credencial");
        var paidOpenRouter = await RustCore.EngineAsync<string>(
            new { operation = "openrouter_correct", model = "openai/gpt-oss-20b", apiKey = "test-only" }, null, CancellationToken.None);
        Check(paidOpenRouter.Available && paidOpenRouter.Error == "invalid_model",
            "Rust rechaza un identificador de OpenRouter sin garantía de coste cero");
        var absentModel = await RustCore.EngineAsync<bool>(new { operation = "whisper_open", modelPath = Path.Combine(root, "no-model.bin") }, null, CancellationToken.None);
        Check(absentModel.Available && absentModel.Error == "whisper_model_failed", "El motor Whisper está incluido en la DLL");
        Check(RustCore.TryInvoke<long>(new { operation = "store_sequence", database = store.DatabasePath, layout = "windows" }, out var sequence, strict: true) && sequence == 0,
            "SQLite Rust abre la base de datos real del host");

        Sql("""
            INSERT INTO meetings(id, title, started_at, ended_at)
            VALUES('legacy-dates', 'Reunión de prueba',
                   '2026-01-15 10:00:00.123+01:00', '2026-01-15 09:30:00.123456+00:00');
            """);
        var meeting = (await store.GetMeetingsAsync()).Single();
        var expectedStart = new DateTimeOffset(2026, 1, 15, 10, 0, 0, 123, TimeSpan.FromHours(1));
        var expectedEnd = new DateTimeOffset(2026, 1, 15, 9, 30, 0, TimeSpan.Zero).AddTicks(1234560);
        Check(meeting.StartedAt.EqualsExact(expectedStart) && meeting.EndedAt?.EqualsExact(expectedEnd) == true,
            "El puente Rust conserva las fechas SQLite de reuniones con fracciones y desplazamiento UTC");
    }

    Check(OpenRouterContextCorrector.ResolveModel("openai/gpt-oss-20b:free") == "openrouter/free" &&
        OpenRouterContextCorrector.ResolveModel("google/gemma-4-26b-a4b-it:free") == "google/gemma-4-26b-a4b-it:free" &&
        !OpenRouterContextCorrector.IsValidModelName("openai/gpt-oss-20b"),
        "Se recupera el modelo gratuito anterior sin convertirlo en un modelo de pago");

    Check(await store.GetStatisticsAsync() == new FlowStatistics(0, 0, 0, 0, 0, 0, 0),
        "El historial vacío muestra ceros, sin métricas de demostración");
    Insert("today", today.AddHours(12), 10, 60);
    Insert("yesterday", today.AddDays(-1).AddHours(12), 20, 60);
    Insert("older", today.AddDays(-2).AddHours(12), 30, 60);
    var stats = await store.GetStatisticsAsync();
    Check(stats == new FlowStatistics(60, 10, 180, 3, 3, 20, 0),
        "Totales reales, velocidad inferior a 210 y racha calculada");

    Sql("DELETE FROM dictations_history WHERE id='today'");
    Check((await store.GetStatisticsAsync()).DayStreak == 2, "La racha sigue activa desde ayer");
    Sql("DELETE FROM dictations_history WHERE id='yesterday'");
    Check((await store.GetStatisticsAsync()).DayStreak == 0, "Un día completo sin uso rompe la racha");
    Sql("DELETE FROM dictations_history");
    Insert("zero-duration", today.AddHours(12), 40, 0);
    Check((await store.GetStatisticsAsync()).AverageWpm == 0, "No se inventa velocidad cuando no hay duración");
    Sql("DELETE FROM dictations_history");
    Insert("fast", today.AddHours(12), 120, 30);
    Check((await store.GetStatisticsAsync()).MinutesSaved == 2.5, "El ahorro usa la hipótesis explícita de 40 palabras/min");
    Sql("DELETE FROM dictations_history");
    Insert("start", today.AddMinutes(1), 3, 1);
    Insert("end", today.AddDays(1).AddMinutes(-1), 5, 1);
    Insert("before", today.AddMinutes(-1), 7, 1);
    Insert("after", today.AddDays(1).AddMinutes(1), 11, 1);
    var todayHistory = await store.GetHistoryAsync(category: "today");
    Check(todayHistory.Select(item => item.Id).Order().SequenceEqual(new[] { "end", "start" }) &&
        (await store.GetStatisticsAsync()).WordsToday == 8,
        "Hoy y las estadísticas comparten los límites del día local");

    // Compare the same query and data; timing is diagnostic, the plan assertion is deterministic.
    Sql("DELETE FROM dictations_history; DROP INDEX ix_dictations_created_at");
    Sql("""
        WITH RECURSIVE n(x) AS (VALUES(1) UNION ALL SELECT x+1 FROM n WHERE x<50000)
        INSERT INTO dictations_history(id, text, created_at)
        SELECT CAST(x AS TEXT), 'Sintético', strftime('%Y-%m-%dT%H:%M:%fZ', '2025-01-01', '+' || x || ' minutes') FROM n;
        """);
    const string query = "SELECT id, text, raw_transcript, duration_seconds, word_count, created_at, app_name, is_favorite FROM dictations_history ORDER BY created_at DESC LIMIT 100";
    double Measure()
    {
        var elapsed = Stopwatch.StartNew();
        for (var run = 0; run < 20; run++)
        {
            using var command = db.CreateCommand();
            command.CommandText = query;
            using var reader = command.ExecuteReader();
            while (reader.Read()) { }
        }
        return elapsed.Elapsed.TotalMilliseconds / 20;
    }
    var before = Measure();
    _ = new LocalOutbox();
    var after = Measure();
    using (var command = db.CreateCommand())
    {
        command.CommandText = "EXPLAIN QUERY PLAN " + query;
        using var reader = command.ExecuteReader();
        var plan = new List<string>();
        while (reader.Read()) plan.Add(reader.GetString(3));
        Check(plan.Any(line => line.Contains("ix_dictations_created_at")) &&
            plan.All(line => !line.Contains("TEMP B-TREE")),
            "El historial reciente utiliza el índice sin ordenar toda la tabla");
    }
    using (var command = db.CreateCommand())
    {
        command.CommandText = "SELECT COUNT(*) FROM dictations_history";
        Check(Convert.ToInt32(command.ExecuteScalar()) == 50000, "La migración del índice conserva los 50.000 registros");
    }
    Check((await store.GetHistoryAsync()).Count == 100, "Se conserva el límite existente de historial");
    Console.WriteLine($"BENCHMARK: 50.000 filas, media de 20 consultas: sin índice {before:F3} ms; con índice {after:F3} ms");

    static byte[] BuildTestWave(int durationMs, Func<int, double, short> sampleGenerator, int sampleRate = 16_000)
    {
        var sampleCount = sampleRate * durationMs / 1_000;
        using var stream = new MemoryStream();
        using var writer = new NAudio.Wave.WaveFileWriter(stream, new NAudio.Wave.WaveFormat(sampleRate, 16, 1));
        var pcm = new byte[sampleCount * sizeof(short)];
        for (var i = 0; i < sampleCount; i++)
        {
            var value = sampleGenerator(i, i * 1_000d / sampleRate);
            BitConverter.TryWriteBytes(pcm.AsSpan(i * sizeof(short), sizeof(short)), value);
        }
        writer.Write(pcm, 0, pcm.Length);
        writer.Flush();
        return stream.ToArray();
    }

    // Range conversion must not include samples outside the selected slice.
    var rawSamples = new short[] { 1000, 2000, 3000, 4000, 5000, 6000 };
    var rawBytes = new byte[rawSamples.Length * 2];
    Buffer.BlockCopy(rawSamples, 0, rawBytes, 0, rawBytes.Length);
    Check(AudioCapture.UseAutomaticDevice("saved", ["default"]),
        "Un micrófono guardado que ya no está activo permite usar el predeterminado");
    Check(!AudioCapture.UseAutomaticDevice("saved", ["default", "SAVED"]),
        "El micrófono guardado vuelve a tener prioridad al reconectarlo");
    Check(!AudioCapture.UseAutomaticDevice("saved", []),
        "Una enumeración vacía permite intentar abrir el micrófono guardado");

    var snapshot = new AudioCaptureSnapshot(rawBytes, new NAudio.Wave.WaveFormat(16000, 16, 1), rawBytes.Length, 0);
    var rangeWave = AudioCapture.ToWhisperWave(snapshot, 2, 10);
    using (var rangeReader = new NAudio.Wave.WaveFileReader(new MemoryStream(rangeWave)))
    {
        var converted = new byte[8];
        Check(rangeReader.Read(converted, 0, converted.Length) == converted.Length && rangeReader.Length == 8,
            "El WAV contiene solo las cuatro muestras del intervalo");
        Check(Enumerable.Range(0, 4).All(i => Math.Abs(BitConverter.ToInt16(converted, i * 2) - rawSamples[i + 1]) <= 1),
            "La conversión por bloques conserva las muestras seleccionadas");
    }
    var pureSilenceWav = BuildTestWave(2_000, (_, _) => 0);
    if (Environment.GetEnvironmentVariable("FLOW_REQUIRE_RUST") == "1")
        Check(RustCore.TrySpeechEnergy(pureSilenceWav, null, null, out var nativeSpeech) && !nativeSpeech,
            "El analizador acústico binario Rust responde directamente");
    Check(!AudioCapture.HasSpeechEnergy(pureSilenceWav), "La puerta de energía rechaza el silencio puro");

    var singleClickWav = BuildTestWave(2_000, (idx, ms) => ms is >= 500 and < 520 ? (short)(Math.Sin(idx * 0.25) * 4_500) : (short)0);
    Check(!AudioCapture.HasSpeechEnergy(singleClickWav), "La puerta de energía rechaza un clic aislado menor de 80 ms");

    var stationaryFanWav = BuildTestWave(2_000, (idx, _) => (short)(Math.Sin(idx * 0.12) * 320));
    Check(!AudioCapture.HasSpeechEnergy(stationaryFanWav), "La puerta de energía rechaza ruido estacionario constante de ventilador");

    var speechThenSilenceWav = BuildTestWave(4_000, (idx, ms) => ms is >= 300 and <= 1_100 ? (short)(Math.Sin(idx * 0.09) * 3_200) : (short)0);
    Check(AudioCapture.HasSpeechEnergy(speechThenSilenceWav), "La puerta de energía detecta habla sostenida normal");
    var continuousSoftWav = BuildTestWave(2_500, (idx, ms) =>
    {
        var envelope = 0.45 + 0.55 * Math.Abs(Math.Sin(ms * Math.PI / 240d));
        return (short)(Math.Sin(idx * 0.11) * 420d * envelope);
    });
    Check(AudioCapture.HasSpeechEnergy(continuousSoftWav), "La puerta de energía detecta habla continua suave (sin silencios largos)");
    Check(AudioCapture.HasSpeechEnergyInRange(speechThenSilenceWav, TimeSpan.FromMilliseconds(300), TimeSpan.FromMilliseconds(1_100)),
        "La comprobación por rango conserva el tramo con voz");
    Check(!AudioCapture.HasSpeechEnergyInRange(speechThenSilenceWav, TimeSpan.FromMilliseconds(1_600), TimeSpan.FromMilliseconds(3_900)),
        "La comprobación por rango detecta silencio en la cola sin voz");
    Check(!DictationTextProcessor.NeedsAudioEnergyConfirmation("Para el metraje de las elecciones", 0.05, -0.20) &&
          DictationTextProcessor.NeedsAudioEnergyConfirmation("Gracias.", 0.05, -0.20),
        "Solo los cierres propensos a alucinación o segmentos de baja confianza requieren confirmación acústica por tramo");

    Check(DictationTextProcessor.CleanAsrSegmentText("Transcribe literalmente las palabras pronunciadas.") == string.Empty,
        "El filtro ASR elimina el eco del antiguo prompt");
    Check(DictationTextProcessor.CleanAsrSegmentText("Gracias por ver el video.") == string.Empty &&
          DictationTextProcessor.CleanAsrSegmentText("Gracias por ver este vídeo.") == string.Empty &&
          DictationTextProcessor.CleanAsrSegmentText("Subtítulos realizados por la comunidad de Amara.org") == string.Empty &&
          DictationTextProcessor.CleanAsrSegmentText("[Música]") == string.Empty,
        "El filtro ASR elimina alucinaciones típicas de cierre y subtítulos");
    Check(DictationTextProcessor.CleanAsrSegmentText("Gracias.", noSpeechProbability: 0.35) == string.Empty,
        "El filtro ASR descarta 'Gracias.' cuando no_speech_prob es elevado");
    Check(DictationTextProcessor.CleanAsrSegmentText("Gracias.", noSpeechProbability: 0.03, avgLogProb: -0.15) == "Gracias.",
        "El filtro ASR conserva 'Gracias.' si se pronunció con claridad");
    Check(DictationTextProcessor.CleanAsrSegmentText("Hola equipo. Gracias por ver el video.") == "Hola equipo.",
        "El filtro ASR limpia alucinaciones pegadas al final de una frase válida");

    Check(!ThemeManager.ResolveIsLight(AppTheme.System, windowsInDarkMode: true) &&
          ThemeManager.ResolveIsLight(AppTheme.System, windowsInDarkMode: false) &&
          !ThemeManager.ResolveIsLight(AppTheme.Dark, windowsInDarkMode: false) &&
          ThemeManager.ResolveIsLight(AppTheme.Light, windowsInDarkMode: true),
        "El tema del sistema sigue el modo claro u oscuro de Windows mientras los fijos se mantienen");

    static bool IsValidBubbleWave(byte[] wav)
    {
        if (wav.Length <= 44 || wav[0] != 'R' || wav[1] != 'I' || wav[2] != 'F' || wav[3] != 'F') return false;
        short peak = 0;
        for (var i = 44; i + 1 < wav.Length; i += 2)
        {
            var sample = Math.Abs(BitConverter.ToInt16(wav, i));
            if (sample > peak) peak = sample;
        }
        var lastSample = Math.Abs(BitConverter.ToInt16(wav, wav.Length - 2));
        return peak is > 1_000 and < 15_000 && lastSample < 50;
    }

    Check(IsValidBubbleWave(SoundManager.CreateStartBubbleWave()) &&
          IsValidBubbleWave(SoundManager.CreateStopBubbleWave()) &&
          IsValidBubbleWave(SoundManager.CreatePasteBubbleWave()),
        "Los sonidos de burbuja al abrir, cerrar y pegar generan WAV PCM válidos sin depender de alertas de Windows");
}
finally
{
    Environment.SetEnvironmentVariable("FLOW_WINDOWS_DATA_ROOT", previousRoot);
    SqliteConnection.ClearAllPools();
    if (Directory.Exists(root)) Directory.Delete(root, recursive: true);
}
