using System.Text.Json;
using System.Text.Json.Serialization;

namespace Loom.Core;

/// <summary>A refusal or failure loom answered with: its own words, never rewritten.</summary>
public sealed class LoomException(string message, string? code = null) : Exception(message)
{
    public string? Code { get; } = code;
}

/// <summary>Every answer is <c>{"ok": value}</c> or <c>{"error": {code, exit, message}}</c>.</summary>
public static class Envelope
{
    public static readonly JsonSerializerOptions Options = new()
    {
        PropertyNamingPolicy = JsonNamingPolicy.SnakeCaseLower,
        PropertyNameCaseInsensitive = true,
        DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull,
        NumberHandling = JsonNumberHandling.AllowReadingFromString,
    };

    /// <summary>The <c>ok</c> value as raw JSON, or the error as a <see cref="LoomException"/>.</summary>
    public static JsonElement Ok(string answer)
    {
        using var document = JsonDocument.Parse(answer);
        var root = document.RootElement;
        if (root.ValueKind == JsonValueKind.Object && root.TryGetProperty("ok", out var ok)) return ok.Clone();
        throw Failure(root);
    }

    public static T Decode<T>(string answer) =>
        Ok(answer).Deserialize<T>(Options) ?? throw new LoomException("Loom returned an empty answer.");

    public static LoomException Failure(string answer)
    {
        try
        {
            using var document = JsonDocument.Parse(answer);
            return Failure(document.RootElement);
        }
        catch (JsonException)
        {
            return new LoomException(answer);
        }
    }

    private static LoomException Failure(JsonElement root)
    {
        if (root.ValueKind == JsonValueKind.Object && root.TryGetProperty("error", out var error) &&
            error.ValueKind == JsonValueKind.Object)
        {
            var message = error.Str("message") ?? "Loom refused without a reason.";
            return new LoomException(message, error.Str("code"));
        }
        return new LoomException("Loom returned an answer this app does not understand.");
    }

    public static string Encode(object? args) => args is null ? "{}" : JsonSerializer.Serialize(args, Options);
}

/// <summary>Tolerant reads of loom's JSON, for pages whose answers grow new fields over time.</summary>
public static class Json
{
    public static JsonElement? Field(this JsonElement element, string name) =>
        element.ValueKind == JsonValueKind.Object && element.TryGetProperty(name, out var value) &&
        value.ValueKind is not (JsonValueKind.Null or JsonValueKind.Undefined)
            ? value
            : null;

    public static string? Str(this JsonElement element, string name) => element.Field(name) is { } value ? Text(value) : null;

    public static long? Num(this JsonElement element, string name) =>
        element.Field(name) is { ValueKind: JsonValueKind.Number } value && value.TryGetInt64(out var number) ? number : null;

    public static double? Real(this JsonElement element, string name) =>
        element.Field(name) is { ValueKind: JsonValueKind.Number } value ? value.GetDouble() : null;

    public static bool Bool(this JsonElement element, string name) =>
        element.Field(name) is { ValueKind: JsonValueKind.True };

    public static IReadOnlyList<JsonElement> List(this JsonElement element, string? name = null)
    {
        var target = name is null ? element : element.Field(name);
        return target is { ValueKind: JsonValueKind.Array } array ? array.EnumerateArray().ToList() : [];
    }

    /// <summary>The first of these fields that holds text.</summary>
    public static string? First(this JsonElement element, params string[] names)
    {
        foreach (var name in names)
        {
            if (element.Str(name) is { Length: > 0 } text) return text;
        }
        return null;
    }

    /// <summary>A value as a reader sees it: text as is, lists joined, objects as key = value.</summary>
    public static string Text(JsonElement value) => value.ValueKind switch
    {
        JsonValueKind.String => value.GetString() ?? "",
        JsonValueKind.Number => value.GetRawText(),
        JsonValueKind.True => "true",
        JsonValueKind.False => "false",
        JsonValueKind.Array => string.Join(", ", value.EnumerateArray().Select(Text)),
        JsonValueKind.Object => string.Join(", ", value.EnumerateObject().OrderBy(p => p.Name, StringComparer.Ordinal)
            .Select(p => $"{p.Name} = {Text(p.Value)}")),
        _ => "—",
    };

    /// <summary>"in_pr" as a reader says it: "in pr".</summary>
    public static string Words(this string text) => text.Replace('_', ' ');

    public static string Capitalized(this string text) =>
        text.Length == 0 ? text : char.ToUpperInvariant(text[0]) + text[1..];
}
