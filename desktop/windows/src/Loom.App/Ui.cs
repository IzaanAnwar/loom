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

    public static Brush TextPrimary => Solid(IsDark ? Argb(0xFF, 0xFF, 0xFF, 0xFF) : Argb(0xE4, 0, 0, 0));
    public static Brush TextSecondary => Solid(IsDark ? Argb(0xC5, 0xFF, 0xFF, 0xFF) : Argb(0x9E, 0, 0, 0));
    public static Brush TextTertiary => Solid(IsDark ? Argb(0x87, 0xFF, 0xFF, 0xFF) : Argb(0x72, 0, 0, 0));
    public static Brush CardBackground => Solid(IsDark ? Argb(0x0D, 0xFF, 0xFF, 0xFF) : Argb(0xB3, 0xFF, 0xFF, 0xFF));
    public static Brush CardStroke => Solid(IsDark ? Argb(0x19, 0, 0, 0) : Argb(0x0F, 0, 0, 0));
    public static Brush Divider => Solid(IsDark ? Argb(0x15, 0xFF, 0xFF, 0xFF) : Argb(0x0F, 0, 0, 0));
    public static Brush SubtleFill => Solid(IsDark ? Argb(0x0F, 0xFF, 0xFF, 0xFF) : Argb(0x09, 0, 0, 0));
    public static Brush Layer => Solid(IsDark ? Argb(0x4C, 0x3A, 0x3A, 0x3A) : Argb(0x80, 0xFF, 0xFF, 0xFF));
    public static Brush Transparent => Solid(Colors.Transparent);
    public static Brush Accent => Solid(AccentColor);
    public static Brush AccentSoft => Solid(Color.FromArgb(0x2E, AccentColor.R, AccentColor.G, AccentColor.B));
    public static Brush Critical => Solid(IsDark ? Argb(0xFF, 0xFF, 0x99, 0xA4) : Argb(0xFF, 0xC4, 0x2B, 0x1C));
    public static Brush Success => Solid(IsDark ? Argb(0xFF, 0x6C, 0xCB, 0x5F) : Argb(0xFF, 0x0F, 0x7B, 0x0F));
    public static Brush Caution => Solid(IsDark ? Argb(0xFF, 0xFC, 0xE1, 0x00) : Argb(0xFF, 0x9D, 0x5D, 0x00));
    public static Brush CautionSoft => Solid(IsDark ? Argb(0x33, 0xFC, 0xE1, 0x00) : Argb(0x26, 0xF7, 0x63, 0x0C));
    public static Brush Merged => Solid(IsDark ? Argb(0xFF, 0xC3, 0x9B, 0xF2) : Argb(0xFF, 0x7A, 0x3E, 0xB8));
    public static Color AccentColor { get; set; } = Argb(0xFF, 0x00, 0x78, 0xD4);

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

    public static Border Card(UIElement content, double padding = 12, double radius = 8) => new()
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
        Child = Text(text, 11, FontWeights.SemiBold, foreground ?? TextPrimary),
        Padding = new Thickness(6, 1, 6, 2),
        CornerRadius = new CornerRadius(8),
        Background = background ?? SubtleFill,
        VerticalAlignment = VerticalAlignment.Center,
    };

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

    /// <summary>A page heading with its count, as the Mac app's SectionHeading.</summary>
    public static FrameworkElement Heading(string title, int count = 0)
    {
        var row = Row(6, Text(title, 18, FontWeights.SemiBold));
        if (count > 0) row.Children.Add(Text(count.ToString(CultureInfo.InvariantCulture), 14, null, TextSecondary));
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
