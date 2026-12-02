using System.Runtime.InteropServices;
using System.Text.Json;

namespace Flow.Windows;

internal static class RustCore
{
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr flow_call([MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void flow_free(IntPtr pointer);

    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr flow_job_new();
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void flow_job_cancel(IntPtr job);
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void flow_job_free(IntPtr job);
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr flow_job_call(IntPtr job, [MarshalAs(UnmanagedType.LPUTF8Str)] string request, byte[] audio, UIntPtr length);
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern int flow_speech_energy([In] byte[] data, UIntPtr length, long startMs, long endMs);

    public static bool TrySpeechEnergy(byte[] data, TimeSpan? start, TimeSpan? end, out bool hasSpeech)
    {
        hasSpeech = false;
        if (_unavailable) return false;
        try
        {
            var result = flow_speech_energy(data, (UIntPtr)data.Length,
                (long)(start?.TotalMilliseconds ?? 0), (long)(end?.TotalMilliseconds ?? 0));
            if (result < 0) return false;
            hasSpeech = result == 1;
            return true;
        }
        catch (DllNotFoundException) { _unavailable = true; return false; }
        catch (EntryPointNotFoundException) { return false; }
        catch (BadImageFormatException) { _unavailable = true; return false; }
    }

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);
    private static bool _unavailable;

    public static bool TryInvoke<T>(object request, out T result, bool strict = false)
    {
        result = default!;
        if (_unavailable) return false;
        IntPtr pointer = IntPtr.Zero;
        try
        {
            pointer = flow_call(JsonSerializer.Serialize(request, JsonOptions));
            if (pointer == IntPtr.Zero) { if (strict) throw new InvalidOperationException("Flow Rust no devolvió respuesta."); return false; }
            using var response = JsonDocument.Parse(Marshal.PtrToStringUTF8(pointer) ?? "{}");
            if (!response.RootElement.TryGetProperty("ok", out var ok) || !ok.GetBoolean()) { if (strict) throw new InvalidOperationException("La operación Rust no se pudo completar."); return false; }
            result = response.RootElement.GetProperty("value").Deserialize<T>(JsonOptions)!;
            return true;
        }
        catch (DllNotFoundException) { _unavailable = true; return false; }
        catch (EntryPointNotFoundException) { _unavailable = true; return false; }
        catch (BadImageFormatException) { _unavailable = true; return false; }
        catch (JsonException) { if (strict) throw; return false; }
        finally { if (pointer != IntPtr.Zero) flow_free(pointer); }
    }

    internal sealed record EngineResult<T>(bool Available, T? Value, string? Error, int? Status);
    public static Task<EngineResult<T>> EngineAsync<T>(object request, byte[]? audio, CancellationToken token)
        => Task.Run(() =>
        {
            token.ThrowIfCancellationRequested();
            if (_unavailable) return new EngineResult<T>(false, default, null, null);
            IntPtr job = IntPtr.Zero;
            IntPtr pointer = IntPtr.Zero;
            try
            {
                job = flow_job_new();
                using (token.Register(() => flow_job_cancel(job)))
                {
                    var bytes = audio ?? Array.Empty<byte>();
                    pointer = flow_job_call(job, JsonSerializer.Serialize(request, JsonOptions), bytes, (UIntPtr)bytes.Length);
                    token.ThrowIfCancellationRequested();
                }
                if (pointer == IntPtr.Zero) return new EngineResult<T>(true, default, "native_error", null);
                using var response = JsonDocument.Parse(Marshal.PtrToStringUTF8(pointer) ?? "{}");
                var root = response.RootElement;
                if (root.GetProperty("ok").GetBoolean())
                    return new EngineResult<T>(true, root.GetProperty("value").Deserialize<T>(JsonOptions), null, null);
                return new EngineResult<T>(true, default,
                    root.TryGetProperty("error", out var error) ? error.GetString() : "native_error",
                    root.TryGetProperty("status", out var status) && status.ValueKind == JsonValueKind.Number ? status.GetInt32() : null);
            }
            catch (DllNotFoundException) { _unavailable = true; return new EngineResult<T>(false, default, null, null); }
            catch (EntryPointNotFoundException) { return new EngineResult<T>(false, default, null, null); }
            catch (BadImageFormatException) { _unavailable = true; return new EngineResult<T>(false, default, null, null); }
            catch (JsonException) { return new EngineResult<T>(true, default, "invalid_response", null); }
            finally
            {
                if (pointer != IntPtr.Zero) flow_free(pointer);
                if (job != IntPtr.Zero) flow_job_free(job);
            }
        }, token);

    public static object CorrectionRequest(string operation, string transcript, DictationCorrectionContext context, string? apiKey = null, string? model = null)
        => new
        {
            operation, text = transcript, apiKey = apiKey ?? "", model = model ?? "",
            targetApp = context.TargetAppName,
            dictionary = context.PersonalDictionary.Select(item => new[] { item.Word, item.Replacement }).ToArray(),
            options = context.Options,
            styleInstruction = context.StyleInstruction
        };
}
