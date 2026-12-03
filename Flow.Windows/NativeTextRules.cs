using System.Runtime.InteropServices;
using System.Text.Json;

namespace Flow.Windows;

internal static class NativeTextRules
{
    private static readonly JsonSerializerOptions WireOptions = new(JsonSerializerDefaults.Web);

    public static T Invoke<T>(object operation)
    {
        var request = JsonSerializer.SerializeToUtf8Bytes(operation, WireOptions);
        var status = Evaluate(request, (nuint)request.Length, out var output);
        if (status != 0)
            throw new InvalidOperationException($"Flow Core no pudo ejecutar la operación de texto ({status}).");

        try
        {
            var bytes = new byte[checked((int)output.Length)];
            Marshal.Copy(output.Data, bytes, 0, bytes.Length);
            return JsonSerializer.Deserialize<T>(bytes, WireOptions)!;
        }
        finally
        {
            Free(output.Data, output.Length);
        }
    }

    public static object CorrectionContext(DictationCorrectionContext? context)
    {
        context ??= new DictationCorrectionContext(null, [], new DictationCorrectionOptions());
        return new
        {
            context.TargetAppName,
            Options = context.Options with { Tone = context.Options.Tone ?? string.Empty },
            Styles = context.Styles is { } styles
                ? new
                {
                    Work = styles.Work ?? string.Empty,
                    Email = styles.Email ?? string.Empty,
                    Code = styles.Code ?? string.Empty,
                    Personal = styles.Personal ?? string.Empty
                }
                : null,
            Dictionary = context.PersonalDictionary.Select(item =>
                new[] { item.Word ?? string.Empty, item.Replacement })
        };
    }

    [StructLayout(LayoutKind.Sequential)]
    private struct TextBuffer
    {
        public nint Data;
        public nuint Length;
    }

    [DllImport("flow_core.dll", EntryPoint = "flow_text_v1", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory)]
    private static extern int Evaluate([In] byte[] data, nuint length, out TextBuffer output);

    [DllImport("flow_core.dll", EntryPoint = "flow_free_text_v1", CallingConvention = CallingConvention.Cdecl, ExactSpelling = true)]
    [DefaultDllImportSearchPaths(DllImportSearchPath.AssemblyDirectory)]
    private static extern void Free(nint data, nuint length);
}
