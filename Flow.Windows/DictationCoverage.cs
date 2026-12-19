using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Flow.Windows;

internal static class DictationCoverage
{
    private static readonly Regex Words = new(@"[\p{L}\p{N}]+", RegexOptions.Compiled | RegexOptions.CultureInvariant);

    private static string[] Tokenize(string text)
    {
        var normalized = new string(text.Normalize(NormalizationForm.FormKD)
            .Where(c => CharUnicodeInfo.GetUnicodeCategory(c) != UnicodeCategory.NonSpacingMark).ToArray());
        return Words.Matches(normalized).Select(match => match.Value.ToLowerInvariant()).ToArray();
    }

    private static bool Informative(string word) => word.Length > 2 && word is not
        ("que" or "con" or "por" or "para" or "del" or "los" or "las" or "una" or "uno" or "sus"
         or "son" or "era" or "como" or "pero" or "este" or "esta" or "ese" or "esa" or "esto"
         or "eso" or "hay" or "fue" or "muy");

    internal static bool PreservesCoverage(string original, string candidate)
    {
        var source = Tokenize(original);
        if (source.Length < 8) return true;
        var edited = Tokenize(candidate);
        var available = edited.GroupBy(word => word).ToDictionary(group => group.Key, group => group.Count());
        var matched = 0;
        foreach (var word in source)
            if (available.TryGetValue(word, out var count) && count > 0)
            {
                available[word] = count - 1;
                matched++;
            }
        if ((long)matched * 100 < (long)source.Length * 75) return false;
        var tail = source.Reverse().Where(Informative).Take(4).ToArray();
        if (tail.Length < 2) return true;
        var editedTail = edited.Reverse().Where(Informative).Take(Math.Max(8, edited.Length / 3)).ToHashSet();
        return tail.Count(editedTail.Contains) >= 2;
    }
}
