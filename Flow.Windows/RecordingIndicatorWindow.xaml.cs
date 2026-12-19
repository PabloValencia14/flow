using System.Runtime.InteropServices;
using System.Windows;
using System.Windows.Documents;
using System.Windows.Input;
using System.Windows.Interop;
using System.Windows.Media;
using System.Windows.Media.Animation;
using System.Windows.Threading;

namespace Flow.Windows;

public partial class RecordingIndicatorWindow : Window
{
    private const int GwlExStyle = -20;
    private const int WsExNoActivate = 0x08000000;
    private const int WsExToolWindow = 0x00000080;

    private readonly DispatcherTimer _durationTimer;
    private DateTime _recordStartTime;
    private bool _showTranscriptPreview;
    private bool _wordByWordPreview = true;
    private string _lastPreviewText = string.Empty;
    private int _visualGeneration;
    private volatile bool _acceptAudioLevels;
    private string _indicatorState = "idle";

    public event Action? CancelRequested;
    public event Action? FinishRequested;

    public RecordingIndicatorWindow()
    {
        InitializeComponent();
        _durationTimer = new DispatcherTimer { Interval = TimeSpan.FromMilliseconds(200) };
        _durationTimer.Tick += (_, _) => UpdateTimer();
        SourceInitialized += OnSourceInitialized;
        ThemeManager.ThemeChanged += OnThemeChanged;
        Closed += (_, _) =>
        {
            ThemeManager.ThemeChanged -= OnThemeChanged;
            StopVisuals();
        };
        ApplyTheme(ThemeManager.IsLightActive);
        PositionTopCenter();
    }

    private void OnThemeChanged(AppTheme _, bool isLight)
    {
        if (!Dispatcher.CheckAccess())
        {
            Dispatcher.BeginInvoke(() => ApplyTheme(isLight));
            return;
        }
        ApplyTheme(isLight);
    }

    public void ApplyTheme(bool isLight)
    {
        PillShadow.Opacity = isLight ? 0.18 : 0.38;
        WaveBarsContainer.ApplyTheme(isLight);
        var indicatorBrushKey = _indicatorState switch
        {
            "processing" or "notice" => "BrushAccentWarning",
            "success" => "BrushAccentSuccess",
            "failed" => "BrushAccentRecording",
            _ => "BrushIslandInk"
        };
        var indicatorBrush = (SolidColorBrush)FindResource(indicatorBrushKey);
        PulseDot.Fill = indicatorBrush;
        PulseRing.Fill = indicatorBrush;
        if (IsVisible && _lastPreviewText.Length > 0)
            RenderTranscriptPreview(_lastPreviewText, _lastPreviewText, settled: _indicatorState == "success");
    }

    public void ShowRecording(bool showTranscriptPreview = false, bool wordByWordPreview = true)
    {
        ++_visualGeneration;
        StopVisuals();
        _indicatorState = "recording";
        PillBorder.BeginAnimation(FrameworkElement.WidthProperty, null);
        PillScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        PillTranslate.BeginAnimation(TranslateTransform.YProperty, null);
        BeginAnimation(OpacityProperty, null);
        _recordStartTime = DateTime.UtcNow;
        _showTranscriptPreview = showTranscriptPreview;
        _wordByWordPreview = wordByWordPreview;
        _lastPreviewText = string.Empty;
        DurationLabel.Text = "0:00";
        FinishBtn.IsEnabled = true;
        CancelBtn.IsEnabled = true;
        Width = 404;
        PillBorder.Width = 344;
        PillBorder.MinHeight = 52;
        TranscriptPreviewText.Inlines.Clear();
        TranscriptPreviewText.BeginAnimation(OpacityProperty, null);
        TranscriptRise.BeginAnimation(TranslateTransform.YProperty, null);
        TranscriptPreviewScroll.Visibility = Visibility.Collapsed;
        WaveBarsContainer.Visibility = Visibility.Visible;
        WaveBarsContainer.Opacity = 1;
        WaveBarsContainer.Width = 224;
        ApplyTheme(ThemeManager.IsLightActive);

        PositionTopCenter();
        AnimateIn();
        StartPulseAnimation();
        WaveBarsContainer.BeginRecording();
        _acceptAudioLevels = true;
        _durationTimer.Start();
    }

    public void SetTranscriptPreview(string text)
    {
        if (!Dispatcher.CheckAccess())
        {
            Dispatcher.BeginInvoke(() => SetTranscriptPreview(text));
            return;
        }

        if (!IsVisible || _indicatorState != "recording" || !_showTranscriptPreview || string.IsNullOrWhiteSpace(text)) return;
        if (text == _lastPreviewText) return;
        var wasExpanded = TranscriptPreviewScroll.Visibility == Visibility.Visible;
        var followEnd = !wasExpanded || TranscriptPreviewScroll.VerticalOffset >= TranscriptPreviewScroll.ScrollableHeight - 2;
        RenderTranscriptPreview(text, _lastPreviewText);
        _lastPreviewText = text;

        if (!wasExpanded)
            ExpandForTranscriptPreview();

        if (!wasExpanded && SystemParameters.ClientAreaAnimation)
            AnimateTranscriptEntry();

        if (followEnd)
            Dispatcher.BeginInvoke(DispatcherPriority.Background, new Action(() => TranscriptPreviewScroll.ScrollToEnd()));
    }

    public void ShowProcessing()
    {
        _indicatorState = "processing";
        _acceptAudioLevels = false;
        _durationTimer.Stop();
        DurationLabel.Text = "Transcribiendo";
        FinishBtn.IsEnabled = false;
        CancelBtn.IsEnabled = false;
        WaveBarsContainer.Width = 124;
        WaveBarsContainer.BeginProcessing();
        PulseDot.Fill = (SolidColorBrush)FindResource("BrushAccentWarning");
        PulseRing.Fill = (SolidColorBrush)FindResource("BrushAccentWarning");
    }

    internal void ShowCorrection()
    {
        if (_indicatorState == "processing") DurationLabel.Text = "Corrigiendo";
    }

    internal Task ShowOutcomeAsync(DictationOutcome outcome) => outcome switch
    {
        DictationOutcome.Pasted => ShowCompletionAsync("Pegado", "success", 900),
        DictationOutcome.Saved => ShowCompletionAsync("Guardado en historial", "notice", 1_700),
        DictationOutcome.Pending => ShowCompletionAsync("Audio pendiente", "notice", 2_500),
        _ => ShowCompletionAsync("Sin texto", "notice", 1_500)
    };

    internal Task ShowFailureAsync(string label) => ShowCompletionAsync(label, "failed", 1_800);

    private async Task ShowCompletionAsync(string label, string state, int milliseconds)
    {
        var generation = ++_visualGeneration;
        _indicatorState = state;
        StopVisuals();
        _showTranscriptPreview = false;
        FinishBtn.IsEnabled = false;
        CancelBtn.IsEnabled = false;
        _lastPreviewText = string.Empty;
        TranscriptPreviewScroll.Visibility = Visibility.Collapsed;
        DurationLabel.Text = label;
        WaveBarsContainer.Visibility = Visibility.Collapsed;
        ApplyTheme(ThemeManager.IsLightActive);
        if (!IsVisible)
        {
            PositionTopCenter();
            AnimateIn();
        }

        await Task.Delay(milliseconds);
        if (generation == _visualGeneration) AnimateOut();
    }

    public void HideImmediate()
    {
        ++_visualGeneration;
        StopVisuals();
        _showTranscriptPreview = false;
        Hide();
    }

    private void AnimateIn()
    {
        Show();
        if (!SystemParameters.ClientAreaAnimation)
        {
            PillScale.ScaleX = PillScale.ScaleY = Opacity = 1;
            PillTranslate.Y = 0;
            return;
        }
        var scaleAnim = new DoubleAnimation(0.52, 1.0, new Duration(TimeSpan.FromMilliseconds(350)))
        {
            EasingFunction = new BackEase { EasingMode = EasingMode.EaseOut, Amplitude = 0.34 }
        };
        var heightAnim = new DoubleAnimation(0.80, 1.0, new Duration(TimeSpan.FromMilliseconds(300)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };
        var opacityAnim = new DoubleAnimation(0.45, 1.0, new Duration(TimeSpan.FromMilliseconds(180)));
        var transAnim = new DoubleAnimation(-14, 0, new Duration(TimeSpan.FromMilliseconds(300)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };

        PillScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
        PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, heightAnim);
        PillTranslate.BeginAnimation(TranslateTransform.YProperty, transAnim);
        BeginAnimation(OpacityProperty, opacityAnim);
    }

    public void AnimateOut()
    {
        var generation = ++_visualGeneration;
        StopVisuals();
        _showTranscriptPreview = false;
        if (!IsVisible) return;
        if (!SystemParameters.ClientAreaAnimation)
        {
            Hide();
            return;
        }
        var scaleAnim = new DoubleAnimation(PillScale.ScaleX, 0.55, new Duration(TimeSpan.FromMilliseconds(190)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };
        var heightAnim = new DoubleAnimation(PillScale.ScaleY, 0.80, new Duration(TimeSpan.FromMilliseconds(190)));
        var transAnim = new DoubleAnimation(PillTranslate.Y, -10, new Duration(TimeSpan.FromMilliseconds(190)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseIn }
        };
        var opacityAnim = new DoubleAnimation(Opacity, 0.0, new Duration(TimeSpan.FromMilliseconds(190)));
        opacityAnim.Completed += (_, _) =>
        {
            if (generation == _visualGeneration) Hide();
        };

        PillScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
        PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, heightAnim);
        PillTranslate.BeginAnimation(TranslateTransform.YProperty, transAnim);
        BeginAnimation(OpacityProperty, opacityAnim);
    }

    private void StopVisuals()
    {
        _acceptAudioLevels = false;
        _durationTimer.Stop();
        WaveBarsContainer.Stop();
        PulseRingScale.BeginAnimation(ScaleTransform.ScaleXProperty, null);
        PulseRingScale.BeginAnimation(ScaleTransform.ScaleYProperty, null);
        PulseRing.BeginAnimation(OpacityProperty, null);
    }

    private void UpdateTimer()
    {
        var elapsed = DateTime.UtcNow - _recordStartTime;
        DurationLabel.Text = $"{(int)elapsed.TotalMinutes}:{elapsed.Seconds:00}";
    }

    private void StartPulseAnimation()
    {
        if (!SystemParameters.ClientAreaAnimation) return;
        var scaleAnim = new DoubleAnimation(1.0, 1.8, new Duration(TimeSpan.FromMilliseconds(800)))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever
        };
        var opacityAnim = new DoubleAnimation(0.4, 0.05, new Duration(TimeSpan.FromMilliseconds(800)))
        {
            AutoReverse = true,
            RepeatBehavior = RepeatBehavior.Forever
        };
        PulseRingScale.BeginAnimation(ScaleTransform.ScaleXProperty, scaleAnim);
        PulseRingScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleAnim);
        PulseRing.BeginAnimation(OpacityProperty, opacityAnim);
    }

    public void SetAudioLevel(float level)
    {
        if (_acceptAudioLevels) WaveBarsContainer.PushLevel(level);
    }

    private void RenderTranscriptPreview(string text, string previous, bool settled = false)
    {
        TranscriptPreviewText.Inlines.Clear();
        var end = text.TrimEnd().Length;
        if (!_wordByWordPreview)
        {
            var blockCommon = 0;
            while (blockCommon < Math.Min(previous.Length, end) && previous[blockCommon] == text[blockCommon])
                blockCommon++;
            while (blockCommon > 0 && blockCommon < end && !char.IsWhiteSpace(text[blockCommon - 1]))
                blockCommon--;
            if (blockCommon > 0) AppendPreviewRun(text[..blockCommon], false);
            if (blockCommon < end) AppendPreviewRun(text[blockCommon..end], false, settled ? -1 : 0);
            return;
        }
        var pendingStart = end;
        if (!settled)
        {
            while (pendingStart > 0 && !char.IsWhiteSpace(text[pendingStart - 1]))
                pendingStart--;
        }

        // Keep unchanged words entirely still, including when a local model
        // revises the last sentence. Only new or edited words fade in.
        var common = 0;
        while (common < Math.Min(previous.Length, pendingStart) && previous[common] == text[common])
            common++;
        while (common > 0 && common < pendingStart && !char.IsWhiteSpace(text[common - 1]))
            common--;
        if (common > 0) AppendPreviewRun(text[..common], false);

        var start = common;
        var word = 0;
        while (start < pendingStart)
        {
            var next = start;
            while (next < pendingStart && !char.IsWhiteSpace(text[next])) next++;
            while (next < pendingStart && char.IsWhiteSpace(text[next])) next++;
            AppendPreviewRun(text[start..next], false, settled || word >= 6 ? -1 : word);
            word++;
            start = next;
        }
        if (pendingStart < end)
        {
            var pending = text[pendingStart..end];
            var previousTrimmed = previous.TrimEnd();
            var previousStart = previousTrimmed.Length;
            while (previousStart > 0 && !char.IsWhiteSpace(previousTrimmed[previousStart - 1]))
                previousStart--;
            var unchanged = previousTrimmed[previousStart..] == pending;
            AppendPreviewRun(pending, true, unchanged ? -1 : Math.Min(word, 5));
        }
    }

    private void AppendPreviewRun(string text, bool pending, int animationIndex = -1)
    {
        var resource = (SolidColorBrush)FindResource(pending ? "BrushIslandPending" : "BrushIslandText");
        if (animationIndex < 0 || !SystemParameters.ClientAreaAnimation)
        {
            TranscriptPreviewText.Inlines.Add(new Run(text) { Foreground = resource });
            return;
        }
        var brush = new SolidColorBrush(resource.Color) { Opacity = 0.16 };
        TranscriptPreviewText.Inlines.Add(new Run(text) { Foreground = brush });
        var animation = new DoubleAnimation(0.16, 1, new Duration(TimeSpan.FromMilliseconds(220)))
        {
            BeginTime = TimeSpan.FromMilliseconds(animationIndex * 38),
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        };
        animation.Completed += (_, _) =>
        {
            brush.Opacity = 1;
            brush.BeginAnimation(SolidColorBrush.OpacityProperty, null);
        };
        brush.BeginAnimation(SolidColorBrush.OpacityProperty, animation);
    }

    private void ExpandForTranscriptPreview()
    {
        var workHeight = SystemParameters.WorkArea.Height;
        TranscriptPreviewScroll.MaxHeight = Math.Clamp(workHeight * 0.42, 100, 400);
        TranscriptPreviewScroll.Visibility = Visibility.Visible;
        PillBorder.MinHeight = 80;
        if (SystemParameters.ClientAreaAnimation)
        {
            var scaleY = new DoubleAnimation(0.76, 1, new Duration(TimeSpan.FromMilliseconds(240)))
            {
                EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
            };
            PillScale.BeginAnimation(ScaleTransform.ScaleYProperty, scaleY);
        }
    }

    private void AnimateTranscriptEntry()
    {
        TranscriptPreviewText.BeginAnimation(OpacityProperty, new DoubleAnimation(0.62, 1, new Duration(TimeSpan.FromMilliseconds(170)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        });
        TranscriptRise.BeginAnimation(TranslateTransform.YProperty, new DoubleAnimation(-4, 0, new Duration(TimeSpan.FromMilliseconds(190)))
        {
            EasingFunction = new CubicEase { EasingMode = EasingMode.EaseOut }
        });
    }

    private void PositionTopCenter()
    {
        var workArea = SystemParameters.WorkArea;
        Left = workArea.Left + (workArea.Width - Width) / 2;
        Top = workArea.Top - 4;
    }

    private void TranscriptPreviewScroll_MouseDown(object sender, MouseButtonEventArgs e)
    {
        // Scrolling and selecting the preview must not start a window drag.
        e.Handled = true;
    }

    private void PillBorder_MouseDown(object sender, MouseButtonEventArgs e)
    {
        if (e.ChangedButton == MouseButton.Left) DragMove();
    }

    private void CancelBtn_Click(object sender, RoutedEventArgs e) => CancelRequested?.Invoke();
    private void FinishBtn_Click(object sender, RoutedEventArgs e) => FinishRequested?.Invoke();

    private void OnSourceInitialized(object? sender, EventArgs e)
    {
        var handle = new WindowInteropHelper(this).Handle;
        var style = GetWindowLong(handle, GwlExStyle);
        SetWindowLong(handle, GwlExStyle, style | WsExNoActivate | WsExToolWindow);
    }

    [DllImport("user32.dll", EntryPoint = "GetWindowLongPtr", SetLastError = true)]
    private static extern nint GetWindowLong(nint handle, int index);

    [DllImport("user32.dll", EntryPoint = "SetWindowLongPtr", SetLastError = true)]
    private static extern nint SetWindowLong(nint handle, int index, nint value);
}
