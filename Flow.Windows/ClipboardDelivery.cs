using System.Runtime.InteropServices;
using System.Windows;

namespace Flow.Windows;

public sealed class ClipboardDelivery
{
    public async Task PasteAsync(string text, nint targetWindow = 0)
    {
        if (string.IsNullOrWhiteSpace(text)) return;
        if (targetWindow == 0 || !IsWindow(targetWindow))
            throw new InvalidOperationException("No hay una ventana de destino disponible.");
        IDataObject? previous = null;
        uint? insertedSequence = null;
        try
        {
            if (GetForegroundWindow() != targetWindow)
            {
                ShowWindow(targetWindow, 9);
                SetForegroundWindow(targetWindow);
                await Task.Delay(80);
            }
            if (GetForegroundWindow() != targetWindow)
                throw new InvalidOperationException("No se pudo enfocar la ventana de destino.");

            previous = await RetryClipboardAsync(Clipboard.GetDataObject);
            var payload = new System.Windows.DataObject(System.Windows.DataFormats.UnicodeText, text);
            await RetryClipboardAsync(() =>
            {
                // This window stays alive through Ctrl+V. An eager OLE flush
                // can fail after Windows has already accepted the new data.
                Clipboard.SetDataObject(payload, false);
                return true;
            });
            insertedSequence = GetClipboardSequenceNumber();
            await Task.Delay(50);
            if (GetForegroundWindow() != targetWindow || GetClipboardSequenceNumber() != insertedSequence)
                throw new InvalidOperationException("La ventana de destino o el portapapeles han cambiado.");
            SendCtrlV();
            await Task.Delay(120);
        }
        finally
        {
            if (insertedSequence is uint sequence && GetClipboardSequenceNumber() == sequence)
            {
                try
                {
                    var restored = await RetryClipboardAsync(() =>
                    {
                        if (GetClipboardSequenceNumber() != sequence) return false;
                        if (previous is null) Clipboard.Clear();
                        else Clipboard.SetDataObject(previous, false);
                        return true;
                    });
                    if (restored && previous is not null) Clipboard.Flush();
                }
                catch (COMException) { }
            }
        }
    }

    private static async Task<T> RetryClipboardAsync<T>(Func<T> action)
    {
        const int clipboardBusy = unchecked((int)0x800401D0);
        const int maxAttempts = 8;
        for (var attempt = 1; ; attempt++)
        {
            try { return action(); }
            catch (COMException error) when (error.HResult == clipboardBusy && attempt < maxAttempts)
            {
                await Task.Delay(60 * attempt);
            }
        }
    }

    private static void SendCtrlV()
    {
        var inputs = new[]
        {
            KeyboardInput(0x11, 0), KeyboardInput(0x56, 0),
            KeyboardInput(0x56, 0x0002), KeyboardInput(0x11, 0x0002)
        };
        var inserted = SendInput((uint)inputs.Length, inputs, Marshal.SizeOf<INPUT>());
        if (inserted != inputs.Length)
        {
            var error = Marshal.GetLastWin32Error();
            throw new InvalidOperationException($"Windows no aceptó la inserción del texto (SendInput={inserted}, error={error}, INPUT={Marshal.SizeOf<INPUT>()} bytes).");
        }
    }

    private static INPUT KeyboardInput(ushort key, uint flags) => new()
    {
        type = 1,
        U = new INPUTUNION { ki = new KEYBDINPUT { wVk = key, dwFlags = flags } }
    };

    [DllImport("user32.dll", SetLastError = true)]
    private static extern uint SendInput(uint count, INPUT[] inputs, int size);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool IsWindow(nint handle);

    [DllImport("user32.dll", SetLastError = true)]
    private static extern bool SetForegroundWindow(nint handle);

    [DllImport("user32.dll")]
    private static extern bool ShowWindow(nint handle, int command);

    [DllImport("user32.dll")]
    private static extern nint GetForegroundWindow();

    [DllImport("user32.dll")]
    private static extern uint GetClipboardSequenceNumber();

    [StructLayout(LayoutKind.Sequential)] private struct INPUT { public uint type; public INPUTUNION U; }
    // En Win64 la unión nativa INPUT ocupa 32 bytes aunque KEYBDINPUT sea menor.
    [StructLayout(LayoutKind.Explicit, Size = 32)] private struct INPUTUNION { [FieldOffset(0)] public KEYBDINPUT ki; }
    [StructLayout(LayoutKind.Sequential)] private struct KEYBDINPUT { public ushort wVk, wScan; public uint dwFlags, time; public nint dwExtraInfo; }
}
