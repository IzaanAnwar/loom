// Fluent tokens and view helpers, adapted from OpenBoard's Ui.cs (MIT). See THIRD_PARTY_NOTICES.md.
using System.Globalization;
using Microsoft.UI;
using Microsoft.UI.Text;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Automation;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Windows.UI;
using FontWeight = Windows.UI.Text.FontWeight;

namespace Loom.App;

/// <summary>Colors are Fluent tokens per theme; everything else follows Windows controls and the system accent.</summary>
public static class Ui
{
    public static bool IsDark { get; set; }

    // CER-850: the mockup's roles, one value per theme (the Mac app's Tokens.swift). Orange means "needs you" only;
    // red means failed only.
    public static Brush TextPrimary => Pick(0x1D1D1F, 0xF2F2F5);
    public static Brush TextSecondary => Pick(0x4F4F55, 0xC9C9CF);
    public static Brush TextTertiary => Pick(0x6E6E73, 0xA1A1A7);
    public static Brush CardBackground => Pick(0xFFFFFF, 0x2A2A2D);
    public static Brush CardStroke => Solid(IsDark ? Argb(0x14, 0xFF, 0xFF, 0xFF) : Argb(0x14, 0, 0, 0));
    public static Brush StrongStroke => Solid(IsDark ? Argb(0x26, 0xFF, 0xFF, 0xFF) : Argb(0x24, 0, 0, 0));
    public static Brush Divider => CardStroke;
    /// <summary>Grouped background: the item panel, the facts box, chips.</summary>
    public static Brush SubtleFill => Pick(0xF5F5F7, 0x242427);
    /// <summary>Control fill: secondary buttons, segmented tracks.</summary>
    public static Brush Fill => Pick(0xEBEBEF, 0x35353A);
    /// <summary>The page: solid, with Mica only behind the navigation pane.</summary>
    public static Brush Layer => Pick(0xFFFFFF, 0x1E1E20);
    public static Brush TrackOff => Pick(0xE1E1E6, 0x46464C);
    public static Brush Transparent => Solid(Colors.Transparent);
    public static Brush Accent => Solid(AccentColor);
    public static Brush AccentSoft => Solid(Color.FromArgb(0x1F, AccentColor.R, AccentColor.G, AccentColor.B));
    public static Brush Critical => Pick(0xC62828, 0xFF7B7B);
    public static Brush CriticalSoft => IsDark ? Solid(Argb(0x1F, 0xFF, 0x7B, 0x7B)) : Pick(0xFDEDED, 0);
    public static Brush Success => Pick(0x1A7F37, 0x5FD68A);
    public static Brush SuccessSoft => IsDark ? Solid(Argb(0x1F, 0x5F, 0xD6, 0x8A)) : Pick(0xE8F5EC, 0);
    /// <summary>Needs you.</summary>
    public static Brush Caution => Pick(0xB45309, 0xFFB35C);
    public static Brush CautionSoft => IsDark ? Solid(Argb(0x1A, 0xFF, 0x9F, 0x0A)) : Pick(0xFFF5E8, 0);
    public static Brush CautionLine => IsDark ? Solid(Argb(0x4D, 0xFF, 0x9F, 0x0A)) : Pick(0xF3D6AC, 0);
    public static Brush Badge => Pick(0xFF9F0A, 0xFF9F0A);
    public static Brush OnBadge => Pick(0x241300, 0x241300);
    public static Brush Merged => Pick(0x6F3CC4, 0xC0A0FF);
    public static Brush MergedSoft => IsDark ? Solid(Argb(0x24, 0xC0, 0xA0, 0xFF)) : Pick(0xF2ECFB, 0);
    public static Brush Live => Pick(0x30B158, 0x30B158);
    public static Brush Quiet => Pick(0xE8890C, 0xE8890C);
    public static Brush Waiting => Pick(0xE8710A, 0xE8710A);
    public static Color AccentColor { get; set; } = Argb(0xFF, 0x00, 0x78, 0xD4);

    private static Brush Pick(uint light, uint dark)
    {
        var hex = IsDark ? dark : light;
        return Solid(Argb(0xFF, (byte)(hex >> 16), (byte)(hex >> 8), (byte)hex));
    }

    public static readonly FontFamily Icons = new("Segoe Fluent Icons, Segoe MDL2 Assets");
    public static readonly FontFamily MonoFont = new("Cascadia Mono, Consolas");

    // Segoe Fluent Icons glyphs.
    public const string GlyphToday = "";
    public const string GlyphBoard = "";
    public const string GlyphAgent = "";
    public const string GlyphDecision = "";
    public const string GlyphRoom = "";
    public const string GlyphRuns = "";
    public const string GlyphRoadmap = "";
    public const string GlyphInsights = "";
    public const string GlyphReleases = "";
    public const string GlyphReviews = "";
    public const string GlyphLearning = "";
    public const string GlyphDocs = "";
    public const string GlyphSearch = "";
    public const string GlyphSettings = "";
    public const string GlyphOverview = "";
    public const string GlyphAdd = "";
    public const string GlyphClose = "";
    public const string GlyphWarning = "";
    public const string GlyphPerson = "";
    public const string GlyphLink = "";
    public const string GlyphLock = "";
    public const string GlyphSend = "";
    public const string GlyphRefresh = "";

    public static Color Argb(byte a, byte r, byte g, byte b) => Color.FromArgb(a, r, g, b);
    public static SolidColorBrush Solid(Color color) => new(color);

    public static T Id<T>(this T element, string id, string? name = null) where T : FrameworkElement
    {
        AutomationProperties.SetAutomationId(element, id);
        if (name is not null) AutomationProperties.SetName(element, name);
        return element;
    }

    public static T Tip<T>(this T element, string tip) where T : FrameworkElement
    {
        ToolTipService.SetToolTip(element, tip);
        if (string.IsNullOrEmpty(AutomationProperties.GetName(element))) AutomationProperties.SetName(element, tip);
        return element;
    }

    public static T Margin<T>(this T element, double left, double top, double right, double bottom) where T : FrameworkElement
    {
        element.Margin = new Thickness(left, top, right, bottom);
        return element;
    }

    public static T Margin<T>(this T element, double all) where T : FrameworkElement
    {
        element.Margin = new Thickness(all);
        return element;
    }

    public static T Align<T>(this T element, HorizontalAlignment horizontal = HorizontalAlignment.Stretch,
        VerticalAlignment vertical = VerticalAlignment.Stretch) where T : FrameworkElement
    {
        element.HorizontalAlignment = horizontal;
        element.VerticalAlignment = vertical;
        return element;
    }

    public static T Center<T>(this T element) where T : FrameworkElement => element.Align(HorizontalAlignment.Center, VerticalAlignment.Center);

    public static T Width<T>(this T element, double width) where T : FrameworkElement
    {
        element.Width = width;
        return element;
    }

    public static TextBlock Text(string text, double size = 14, FontWeight? weight = null, Brush? brush = null, bool wrap = false)
    {
        return new TextBlock
        {
            Text = text,
            FontSize = size,
            FontWeight = weight ?? FontWeights.Normal,
            Foreground = brush ?? TextPrimary,
            TextTrimming = TextTrimming.CharacterEllipsis,
            TextWrapping = wrap ? TextWrapping.Wrap : TextWrapping.NoWrap,
            VerticalAlignment = VerticalAlignment.Center,
        };
    }

    /// <summary>Text the owner can select and copy, wrapped.</summary>
    public static TextBlock Prose(string text, Brush? brush = null, double size = 14)
    {
        var block = Text(text, size, null, brush, wrap: true);
        block.IsTextSelectionEnabled = true;
        block.TextTrimming = TextTrimming.None;
        return block;
    }

    public static TextBlock Caption(string text, Brush? brush = null) => Text(text, 12, null, brush ?? TextSecondary);
    public static TextBlock BodyStrong(string text) => Text(text, 14, FontWeights.SemiBold);
    public static TextBlock Subtitle(string text) => Text(text, 20, FontWeights.SemiBold);
    public static TextBlock Title(string text) => Text(text, 28, FontWeights.SemiBold);
    public static TextBlock Mono(string text, Brush? brush = null)
    {
        var block = Text(text, 12, null, brush ?? TextSecondary);
        block.FontFamily = MonoFont;
        return block;
    }

    public static FontIcon Icon(string glyph, double size = 16, Brush? brush = null)
    {
        var icon = new FontIcon { Glyph = glyph, FontSize = size, FontFamily = Icons, VerticalAlignment = VerticalAlignment.Center };
        if (brush is not null) icon.Foreground = brush;
        return icon;
    }

    public static StackPanel Row(double spacing, params UIElement?[] children)
    {
        var panel = new StackPanel { Orientation = Orientation.Horizontal, Spacing = spacing };
        foreach (var child in children) if (child is not null) panel.Children.Add(child);
        return panel;
    }

    public static StackPanel Column(double spacing, params UIElement?[] children)
    {
        var panel = new StackPanel { Orientation = Orientation.Vertical, Spacing = spacing };
        foreach (var child in children) if (child is not null) panel.Children.Add(child);
        return panel;
    }

    public static Grid Columns(string definition, params UIElement?[] children)
    {
        var grid = new Grid { ColumnSpacing = 8 };
        foreach (var part in definition.Split(',', StringSplitOptions.TrimEntries))
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = Length(part) });
        }
        for (var index = 0; index < children.Length; index++)
        {
            if (children[index] is not FrameworkElement child) continue;
            Grid.SetColumn(child, index);
            grid.Children.Add(child);
        }
        return grid;
    }

    public static Grid Rows(string definition, params UIElement?[] children)
    {
        var grid = new Grid();
        foreach (var part in definition.Split(',', StringSplitOptions.TrimEntries))
        {
            grid.RowDefinitions.Add(new RowDefinition { Height = Length(part) });
        }
        for (var index = 0; index < children.Length; index++)
        {
            if (children[index] is not FrameworkElement child) continue;
            Grid.SetRow(child, index);
            grid.Children.Add(child);
        }
        return grid;
    }

    private static GridLength Length(string part) => part switch
    {
        "auto" => GridLength.Auto,
        "*" => new GridLength(1, GridUnitType.Star),
        _ when part.EndsWith('*') => new GridLength(double.Parse(part[..^1], CultureInfo.InvariantCulture), GridUnitType.Star),
        _ => new GridLength(double.Parse(part, CultureInfo.InvariantCulture)),
    };

    public static Border Card(UIElement content, double padding = 12, double radius = 10) => new()
    {
        Child = content,
        Padding = new Thickness(padding),
        CornerRadius = new CornerRadius(radius),
        Background = CardBackground,
        BorderBrush = CardStroke,
        BorderThickness = new Thickness(1),
    };

    /// <summary>A small rounded label, such as "Merge gate".</summary>
    public static Border Chip(string text, Brush? background = null, Brush? foreground = null) => new()
    {
        Child = Text(text, 12, FontWeights.SemiBold, foreground ?? TextSecondary),
        Padding = new Thickness(6, 1, 6, 2),
        CornerRadius = new CornerRadius(5),
        Background = background ?? SubtleFill,
        BorderBrush = background is null ? CardStroke : Transparent,
        BorderThickness = new Thickness(1),
        VerticalAlignment = VerticalAlignment.Center,
    };

    public enum Tone { Neutral, Ok, Bad, Ask, Merged, Accent }

    /// <summary>A fact or state as a chip: its colour always comes with its word.</summary>
    public static Border ToneChip(string text, Tone tone = Tone.Neutral)
    {
        var chip = tone switch
        {
            Tone.Ok => Chip(text, SuccessSoft, Success),
            Tone.Bad => Chip(text, CriticalSoft, Critical),
            Tone.Ask => Chip(text, CautionSoft, Caution),
            Tone.Merged => Chip(text, MergedSoft, Merged),
            Tone.Accent => Chip(text, AccentSoft, Accent),
            _ => Chip(text),
        };
        if (tone == Tone.Ask) chip.BorderBrush = CautionLine;
        return chip;
    }

    public static readonly string[] Stages = ["planned", "building", "in_pr", "merged", "on_qa", "qa_verified", "in_prod"];
    public static readonly string[] StageNames = ["Planned", "Building", "In PR", "Merged", "On QA", "Verified", "In prod"];

    public static string StageName(string stage)
    {
        var index = Array.IndexOf(Stages, stage);
        return index >= 0 ? StageNames[index] : stage.Replace('_', ' ');
    }

    /// <summary>Seven steps filled from facts: done steps grey, the current one the accent, shipped all green.</summary>
    public static FrameworkElement StageTrack(string stage, double width = 84, bool large = false)
    {
        var index = Array.IndexOf(Stages, stage);
        var grid = new Grid { ColumnSpacing = large ? 3 : 2, Width = large ? double.NaN : width, VerticalAlignment = VerticalAlignment.Center };
        for (var step = 0; step < Stages.Length; step++)
        {
            grid.ColumnDefinitions.Add(new ColumnDefinition { Width = new GridLength(1, GridUnitType.Star) });
            var fill = stage == "in_prod" ? Success : index < 0 ? TrackOff : step < index ? TextTertiary : step == index ? Accent : TrackOff;
            var bar = new Border { Height = large ? 6 : 4, CornerRadius = new CornerRadius(large ? 3 : 2), Background = fill };
            Grid.SetColumn(bar, step);
            grid.Children.Add(bar);
        }
        AutomationProperties.SetName(grid, index >= 0 ? $"Stage {index + 1} of 7: {StageNames[index]}" : $"Stage: {stage}");
        return grid;
    }

    /// <summary>A session's health: working, quiet, waits on you, or gone.</summary>
    public static FrameworkElement Dot(string? state, double size = 7)
    {
        var dot = new Border { Width = size, Height = size, CornerRadius = new CornerRadius(size / 2), VerticalAlignment = VerticalAlignment.Center };
        switch (state)
        {
            case "working" or "live": dot.Background = Live; break;
            case "quiet" or "idle": dot.Background = Quiet; break;
            case "waits": dot.Background = Waiting; break;
            default: dot.BorderBrush = TextTertiary; dot.BorderThickness = new Thickness(1.5); break;
        }
        return dot;
    }

    private static readonly uint[] AvatarColors = [0x8A6BD1, 0x2F8F83, 0xC0673A, 0x5A6270, 0x3D7BC4, 0xA4506B];

    /// <summary>A person's initial on a muted colour of their own.</summary>
    public static FrameworkElement Avatar(string name, double size = 20)
    {
        uint hash = 2166136261;
        foreach (var c in name.ToLowerInvariant()) hash = (hash ^ c) * 16777619;
        var hex = AvatarColors[hash % (uint)AvatarColors.Length];
        var letter = name.Trim().Length > 0 ? name.Trim()[..1].ToUpperInvariant() : "–";
        var label = Text(letter, size * 0.5, FontWeights.SemiBold, Solid(Colors.White));
        label.HorizontalAlignment = HorizontalAlignment.Center;
        return new Border
        {
            Width = size,
            Height = size,
            CornerRadius = new CornerRadius(size / 2),
            Background = Solid(Argb(0xFF, (byte)(hex >> 16), (byte)(hex >> 8), (byte)hex)),
            Child = label,
            VerticalAlignment = VerticalAlignment.Center,
        }.Tip(name);
    }

    /// <summary>A group of rows or a section on solid colour, radius 12.</summary>
    public static Border Group(UIElement content, double padding = 6) => Card(content, padding, 12);

    /// <summary>A notice on the needs-you colour: the cause, and what clears it.</summary>
    public static Border Banner(string title, string? detail, params UIElement[] actions)
    {
        var column = Column(6, Text(title, 14, FontWeights.SemiBold, TextPrimary, wrap: true));
        if (detail is not null) column.Children.Add(Prose(detail, TextSecondary, 12));
        foreach (var action in actions) column.Children.Add(action);
        return new Border
        {
            Child = Row(10, Icon(GlyphWarning, 14, Caution), column),
            Padding = new Thickness(14, 12, 14, 12),
            CornerRadius = new CornerRadius(10),
            Background = CautionSoft,
            BorderBrush = CautionLine,
            BorderThickness = new Thickness(1),
        };
    }

    /// <summary>A small heading inside a group: "Building 3".</summary>
    public static FrameworkElement MiniHead(string title, int? count = null)
    {
        var row = Row(6, Text(title, 12, FontWeights.SemiBold, TextSecondary));
        if (count is { } n) row.Children.Add(Text(n.ToString(CultureInfo.InvariantCulture), 12, null, TextTertiary));
        return row.Margin(10, 12, 10, 4);
    }

    public static Button Button(string text, Action click, bool accent = false, string? glyph = null)
    {
        var label = Text(text, 14, accent ? FontWeights.SemiBold : null);
        label.ClearValue(TextBlock.ForegroundProperty);
        var button = new Button
        {
            Content = glyph is null ? label : Row(8, Icon(glyph, 14), label),
            MinHeight = 32,
        };
        if (accent) button.Style = (Style)Application.Current.Resources["AccentButtonStyle"];
        AutomationProperties.SetName(button, text);
        button.Click += (_, _) => click();
        return button;
    }

    public static Button IconButton(string glyph, string tip, Action click, double size = 16)
    {
        var button = new Button
        {
            Content = Icon(glyph, size),
            Padding = new Thickness(8, 6, 8, 6),
            Background = Transparent,
            BorderBrush = Transparent,
        };
        button.Tip(tip);
        button.Click += (_, _) => click();
        return button;
    }

    /// <summary>A whole row that opens something: no chrome until hovered.</summary>
    public static Button Subtle(UIElement content, Action click, bool selected = false)
    {
        var button = new Button
        {
            Content = content,
            Background = selected ? AccentSoft : Transparent,
            BorderBrush = Transparent,
            HorizontalContentAlignment = HorizontalAlignment.Stretch,
            HorizontalAlignment = HorizontalAlignment.Stretch,
            Padding = new Thickness(8, 5, 8, 5),
            CornerRadius = new CornerRadius(6),
        };
        button.Click += (_, _) => click();
        return button;
    }

    public static MenuFlyoutItem Item(string text, Action click, string? glyph = null, string? id = null)
    {
        var item = new MenuFlyoutItem { Text = text };
        if (glyph is not null) item.Icon = new FontIcon { Glyph = glyph, FontFamily = Icons };
        if (id is not null) AutomationProperties.SetAutomationId(item, id);
        item.Click += (_, _) => click();
        return item;
    }

    public static MenuFlyout Menu(params MenuFlyoutItemBase?[] items)
    {
        var menu = new MenuFlyout();
        foreach (var item in items) if (item is not null) menu.Items.Add(item);
        return menu;
    }

    public static FrameworkElement Unavailable(string glyph, string title, string description, params UIElement[] actions)
    {
        var detail = Text(description, 14, null, TextSecondary, wrap: true);
        detail.TextAlignment = TextAlignment.Center;
        detail.MaxWidth = 440;
        detail.IsTextSelectionEnabled = true;
        var column = Column(12, Icon(glyph, 40, TextTertiary).Center(), Subtitle(title).Center(), detail.Center());
        if (actions.Length > 0) column.Children.Add(Row(8, actions).Center());
        return column.Center().Margin(24);
    }

    public static ScrollViewer Scroll(UIElement content, bool horizontal = false) => new()
    {
        Content = content,
        HorizontalScrollBarVisibility = horizontal ? ScrollBarVisibility.Auto : ScrollBarVisibility.Disabled,
        HorizontalScrollMode = horizontal ? ScrollMode.Enabled : ScrollMode.Disabled,
        VerticalScrollBarVisibility = horizontal ? ScrollBarVisibility.Disabled : ScrollBarVisibility.Auto,
        VerticalScrollMode = horizontal ? ScrollMode.Disabled : ScrollMode.Enabled,
    };

    /// <summary>A section's title with its count, as the Mac app's SectionHead (15 pt there, 18 here).</summary>
    public static FrameworkElement Heading(string title, int count = 0)
    {
        var row = Row(8, Text(title, 18, FontWeights.SemiBold));
        if (count > 0) row.Children.Add(Text(count.ToString(CultureInfo.InvariantCulture), 14, null, TextTertiary));
        return row.Margin(0, 0, 0, 4);
    }

    /// <summary>loom's timestamps ("2026-12-08T08:15:44.830Z") as "3 h ago".</summary>
    public static string Ago(string? stamp)
    {
        if (stamp is null || !DateTimeOffset.TryParse(stamp, CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal, out var at)) return "";
        var span = DateTimeOffset.UtcNow - at;
        if (span < TimeSpan.Zero) span = TimeSpan.Zero;
        if (span.TotalMinutes < 1) return "now";
        if (span.TotalHours < 1) return $"{(int)span.TotalMinutes} min ago";
        if (span.TotalDays < 1) return $"{(int)span.TotalHours} h ago";
        return $"{(int)span.TotalDays} d ago";
    }

    /// <summary>A PR's CI as a color: merged purple, green, red, orange, else quiet.</summary>
    public static Brush CiBrush(string state, string ci) => state == "merged" ? Merged : ci switch
    {
        "success" => Success,
        "failure" => Critical,
        "pending" => Caution,
        _ => TextSecondary,
    };

    public static void Open(string url)
    {
        if (Uri.TryCreate(url, UriKind.Absolute, out var uri) && uri.Scheme is "https" or "http")
        {
            _ = Windows.System.Launcher.LaunchUriAsync(uri);
        }
    }
}
