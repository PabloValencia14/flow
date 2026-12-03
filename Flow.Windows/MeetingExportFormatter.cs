namespace Flow.Windows;

public static class MeetingExportFormatter
{
    public static string Markdown(MeetingHistoryItem meeting)
        => NativeTextRules.Invoke<string>(new
        {
            Operation = "export_meeting_markdown",
            Meeting = new
            {
                meeting.Title,
                Date = $"{meeting.StartedAt:dd/MM/yyyy HH:mm}",
                meeting.Id,
                meeting.Summary,
                meeting.Transcript,
                Participants = meeting.Participants.Select(item => item ?? string.Empty),
                Agreements = meeting.Agreements.Select(item => item ?? string.Empty),
                Tasks = meeting.Tasks.Select(item => item ?? string.Empty),
                Segments = GetSegments(meeting)
            }
        });

    public static string Text(MeetingHistoryItem meeting)
        => NativeTextRules.Invoke<string>(new
        {
            Operation = "export_meeting_text",
            meeting.Transcript,
            Segments = GetSegments(meeting)
        });

    public static string SafeName(string value)
        => NativeTextRules.Invoke<string>(new { Operation = "safe_windows_name", Value = value ?? string.Empty });

    private static object GetSegments(MeetingHistoryItem meeting)
        => meeting.Segments.Select(segment => new
        {
            Speaker = segment.Speaker ?? string.Empty,
            segment.StartMs,
            Text = segment.Text ?? string.Empty
        });
}
