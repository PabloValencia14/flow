using System.Runtime.InteropServices;
using System.Text.Json;

namespace Flow.Windows;

internal static class RustCore
{
    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern IntPtr flow_call([MarshalAs(UnmanagedType.LPUTF8Str)] string request);

    [DllImport("flow_native", CallingConvention = CallingConvention.Cdecl)]
    private static extern void flow_free(IntPtr pointer);

    private static readonly JsonSerializerOptions JsonOptions = new(JsonSerializerDefaults.Web);
    private static bool _unavailable;

    public static bool TryInvoke<T>(object request, out T result)
    {
        result = default!;
        if (_unavailable) return false;
        IntPtr pointer = IntPtr.Zero;
        try
        {
            pointer = flow_call(JsonSerializer.Serialize(request, JsonOptions));
            if (pointer == IntPtr.Zero) return false;
            using var response = JsonDocument.Parse(Marshal.PtrToStringUTF8(pointer) ?? "{}");
            if (!response.RootElement.TryGetProperty("ok", out var ok) || !ok.GetBoolean()) return false;
            result = response.RootElement.GetProperty("value").Deserialize<T>(JsonOptions)!;
            return true;
        }
        catch (DllNotFoundException) { _unavailable = true; return false; }
        catch (EntryPointNotFoundException) { _unavailable = true; return false; }
        catch (BadImageFormatException) { _unavailable = true; return false; }
        catch (JsonException) { return false; }
        finally { if (pointer != IntPtr.Zero) flow_free(pointer); }
    }
}
