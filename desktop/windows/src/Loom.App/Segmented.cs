using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>A segmented choice (Windows has none built in): toggle buttons where exactly one is on.</summary>
public sealed class Segmented
{
    private readonly List<Microsoft.UI.Xaml.Controls.Primitives.ToggleButton> buttons = [];

    public Segmented(string id, IReadOnlyList<string> labels)
    {
        var row = Ui.Row(0);
        foreach (var label in labels)
        {
            var button = new Microsoft.UI.Xaml.Controls.Primitives.ToggleButton
            {
                Content = label,
                MinWidth = 64,
                IsChecked = buttons.Count == 0,
            }.Id($"{id}-{label.ToLowerInvariant()}", label);
            button.Click += (_, _) => Pick(label);
            buttons.Add(button);
            row.Children.Add(button);
        }
        Value = labels[0];
        this.row = row;
    }

    private readonly StackPanel row;

    /// <summary>The buttons, taken out of wherever a page drew them last, so a redrawn page can place them again.</summary>
    public FrameworkElement Element
    {
        get
        {
            if (row.Parent is Panel panel) panel.Children.Remove(row);
            return row;
        }
    }
    public string Value { get; private set; }
    public event Action? Changed;

    public void Pick(string label)
    {
        foreach (var button in buttons) button.IsChecked = (string)button.Content == label;
        if (Value == label) return;
        Value = label;
        Changed?.Invoke();
    }
}
