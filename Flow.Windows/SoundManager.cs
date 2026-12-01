using System.IO;
using System.Media;
using System.Runtime.InteropServices;

namespace Flow.Windows;

public static class SoundManager
{
    private static readonly Lazy<byte[]> StartBubbleWave = new(CreateStartBubbleWave);
    private static readonly Lazy<byte[]> StopBubbleWave = new(CreateStopBubbleWave);
    private static readonly Lazy<byte[]> PasteBubbleWave = new(CreatePasteBubbleWave);

    private static string? _startSoundPath;
    private static string? _stopSoundPath;
    private static string? _pasteSoundPath;
    private static bool _initialized;

    public static bool SoundEnabled { get; set; } = true;

    private static void Initialize()
    {
        if (_initialized) return;
        _initialized = true;

        var baseDir = AppDomain.CurrentDomain.BaseDirectory;
        var localSoundDir = Path.Combine(baseDir, "Assets", "Sounds");
        if (!Directory.Exists(localSoundDir)) return;

        _startSoundPath = Path.Combine(localSoundDir, "dictation-start.wav");
        _stopSoundPath = Path.Combine(localSoundDir, "dictation-stop.wav");
        _pasteSoundPath = Path.Combine(localSoundDir, "paste.wav");
    }

    public static void PlayStart()
    {
        if (!SoundEnabled) return;
        Initialize();
        PlaySound(_startSoundPath, StartBubbleWave.Value);
    }

    public static void PlayStop()
    {
        if (!SoundEnabled) return;
        Initialize();
        PlaySound(_stopSoundPath, StopBubbleWave.Value);
    }

    public static void PlayPaste()
    {
        if (!SoundEnabled) return;
        Initialize();
        PlaySound(_pasteSoundPath, PasteBubbleWave.Value);
    }

    public static byte[] CreateStartBubbleWave() => CreateBubbleWave(0);
    public static byte[] CreateStopBubbleWave() => CreateBubbleWave(1);
    public static byte[] CreatePasteBubbleWave() => CreateBubbleWave(2);

    private static byte[] CreateBubbleWave(uint kind)
    {
        var length = GenerateBubbleWave(kind, null, 0);
        if (length == 0)
            throw new InvalidOperationException("Flow Core no pudo generar el aviso sonoro.");

        var wave = new byte[checked((int)length)];
        if (GenerateBubbleWave(kind, wave, length) != length)
            throw new InvalidOperationException("Flow Core devolvió un tamaño de audio inesperado.");
        return wave;
    }

    [DllImport("flow_core.dll", EntryPoint = "flow_bubble_wave_v1", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory)]
    private static extern nuint GenerateBubbleWave(uint kind, [Out] byte[]? wave, nuint length);

    private static void PlaySound(string? overridePath, byte[] synthesizedWave)
    {
        Task.Run(() =>
        {
            try
            {
                if (!string.IsNullOrEmpty(overridePath) && File.Exists(overridePath))
                {
                    using var player = new SoundPlayer(overridePath);
                    player.PlaySync();
                    return;
                }

                using var stream = new MemoryStream(synthesizedWave, writable: false);
                using var synthesizedPlayer = new SoundPlayer(stream);
                synthesizedPlayer.PlaySync();
            }
            catch
            {
                // Silently handle any audio device playback issues
            }
        });
    }
}
