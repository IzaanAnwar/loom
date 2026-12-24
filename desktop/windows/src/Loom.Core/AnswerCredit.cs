using System.Text.Json;

namespace Loom.Core;

/// <summary>Who gave an answer, from loom's record of it: "You said" only for the owner's own.</summary>
public static class AnswerCredit
{
    public static string Words(JsonElement decision)
    {
        if (decision.Str("answer") is not { } answer) return "Closed without an answer";
        var quoted = $"“{answer}”";
        var from = decision.Field("answer_from");
        var actor = from?.Str("actor") ?? decision.Str("answered_by") ?? "";
        var via = from?.Str("via");
        if (via == "rule" || actor == "service:rules")
        {
            var rule = from?.Str("context")?.Split(':')[0];
            return rule is { } id && id.StartsWith("R-", StringComparison.Ordinal) ? $"Answered by rule {id} {quoted}" : $"Answered by a rule {quoted}";
        }
        if (actor == "service:loom") return $"loom answered (full throttle) {quoted}";
        if (via == "council" || actor == "service:council") return $"loom’s checks answered {quoted}";
        if (via == "import") return $"Imported answer {quoted}";
        if (via == "session" || actor.StartsWith("agent:", StringComparison.Ordinal))
        {
            var agent = from?.Str("handle") ?? (actor == "agent:main" ? "A session" : "A helper agent");
            if (decision.Str("answered_grant") is not null) return $"{agent} answered under your grant {quoted}";
            if (from?.Bool("relayed") == true) return $"{agent} passed on your answer {quoted}";
            return $"{agent} answered {quoted}";
        }
        if (actor.StartsWith("service:", StringComparison.Ordinal)) return $"loom answered {quoted}";
        return $"You said {quoted}";
    }
}
