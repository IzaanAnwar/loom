// Space themes over Mica, adapted from OpenBoard's ThemeBackdrop.cs and ThemeEditor.cs (MIT). See
// THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Controls.Primitives;
using Microsoft.UI.Xaml.Media;
using Windows.UI;

namespace Loom.App;

/// <summary>The tint behind the window for the space showing: its colors as a soft gradient over Mica, and its light,
/// dark or system look. Every space shows plain Mica.</summary>
public sealed class SpaceBackdrop
{
    private readonly Microsoft.UI.Xaml.Shapes.Rectangle layer = new() { IsHitTestVisible = false };
    private readonly LinearGradientBrush brush = new() { StartPoint = new(0, 0), EndPoint = new(1, 1) };

    public SpaceBackdrop() => layer.Fill = brush;

    public FrameworkElement Element => layer;

    public void Render(SpaceStyle? style)
    {
        if (style is null || style.Colors.Count == 0 || style.Intensity <= 0)
        {
            layer.Visibility = Visibility.Collapsed;
            return;
        }
        layer.Visibility = Visibility.Visible;
        brush.GradientStops.Clear();
        var colors = style.Colors.Take(3).Select(Parse).ToList();
        for (var index = 0; index < colors.Count; index++)
        {
            brush.GradientStops.Add(new GradientStop { Color = colors[index], Offset = colors.Count == 1 ? 0 : index / (double)(colors.Count - 1) });
        }
        if (colors.Count == 1) brush.GradientStops.Add(new GradientStop { Color = Color.FromArgb(0, colors[0].R, colors[0].G, colors[0].B), Offset = 1 });
        layer.Opacity = Math.Clamp(style.Intensity, 0, 100) / 100.0 * 0.35;
    }

    public static ElementTheme Theme(SpaceStyle? style) => style?.Mode switch
    {
        "light" => ElementTheme.Light,
        "dark" => ElementTheme.Dark,
        _ => Program.Theme,
    };

    public static Color Parse(string hex)
    {
        var digits = hex.TrimStart('#');
        return digits.Length == 6 && int.TryParse(digits, System.Globalization.NumberStyles.HexNumber, null, out var value)
            ? Color.FromArgb(0xFF, (byte)(value >> 16), (byte)(value >> 8), (byte)value)
            : Color.FromArgb(0xFF, 0x80, 0x80, 0x80);
    }
}

/// <summary>Edits a space's theme: up to three colors from the palette, the look (system, light, dark) and the
/// tint's strength; Reset goes back to the space's own color.</summary>
public static class ThemeEditor
{
    public static async Task ShowAsync(MainWindow shell, string key, string name)
    {
        if (shell.Content.XamlRoot is null) return;
        var style = shell.Settings.Style(key);
        var picked = new List<string>(style.Colors);
        var swatches = Ui.Row(6);
        foreach (var hex in SpaceStyle.Palette)
        {
            var toggle = new ToggleButton
            {
                Width = 32,
                Height = 32,
                IsChecked = picked.Contains(hex),
                Background = Ui.Solid(SpaceBackdrop.Parse(hex)),
            }.Id($"theme-color-{hex.TrimStart('#')}", hex);
            toggle.Click += (_, _) =>
            {
                if (toggle.IsChecked == true)
                {
                    picked.Add(hex);
                    if (picked.Count > 3) picked.RemoveAt(0);
                }
                else picked.Remove(hex);
                foreach (var other in swatches.Children.OfType<ToggleButton>()) other.IsChecked = picked.Contains((string)Microsoft.UI.Xaml.Automation.AutomationProperties.GetName(other));
            };
            swatches.Children.Add(toggle);
        }
        var mode = new Segmented("theme-mode", ["System", "Light", "Dark"]);
        mode.Pick(style.Mode switch { "light" => "Light", "dark" => "Dark", _ => "System" });
        var intensity = new Slider { Header = "Tint", Minimum = 0, Maximum = 100, Value = style.Intensity }.Id("theme-intensity");
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = $"Theme for {name}",
            Content = Ui.Column(14, Ui.Caption("Up to three colors, blended behind the window."), swatches, mode.Element, intensity).Width(420),
            PrimaryButtonText = "Save",
            SecondaryButtonText = "Reset",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("theme-editor");
        var result = await dialog.ShowAsync();
        if (result == ContentDialogResult.None) return;
        shell.Settings.Save(values =>
        {
            var styles = new Dictionary<string, SpaceStyle>(values.Styles);
            if (result == ContentDialogResult.Secondary) styles.Remove(key);
            else styles[key] = new SpaceStyle { Colors = picked, Mode = mode.Value == "System" ? "auto" : mode.Value.ToLowerInvariant(), Intensity = (int)intensity.Value };
            return values with { Styles = styles };
        });
        shell.ApplySpaceTheme();
    }
}
