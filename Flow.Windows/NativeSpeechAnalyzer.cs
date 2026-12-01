using System.Runtime.InteropServices;

namespace Flow.Windows;

internal static class NativeSpeechAnalyzer
{
    public static bool TryAnalyze(byte[] wav, TimeSpan? start, TimeSpan? end, out bool hasSpeech)
    {
        var result = AnalyzeWaveSpeech(wav, (nuint)wav.Length, start?.Ticks ?? 0L, end?.Ticks ?? 0L);
        hasSpeech = result == 1;
        return result switch
        {
            -1 => false,
            0 or 1 => true,
            _ => throw new InvalidOperationException($"Flow Core devolvió un estado de análisis inesperado ({result}).")
        };
    }

    [DllImport("flow_core.dll", EntryPoint = "flow_analyze_wave_speech_v1", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory)]
    private static extern int AnalyzeWaveSpeech([In] byte[] wav, nuint length, long startTicks, long endTicks);
}
