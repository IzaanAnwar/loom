// The search palette, adapted from OpenBoard's SearchPalette.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.System;

namespace Loom.App;

/// <summary>Ctrl+K: every page, the new item command, and every shared and agent item, filtered as you type; Enter
/// opens the highlighted one. The last entry searches everything loom keeps for the words.</summary>
public sealed class SearchPalette
{
    private sealed record Entry(string Title, string Glyph, string Id, Action Activate);

    private readonly MainWindow shell;
    private readonly TextBox query = new() { PlaceholderText = "Search or run a command" };
    private readonly ListView list = new() { SelectionMode = ListViewSelectionMode.Single, MaxHeight = 340 };
    private List<Entry> results = [];
    private ContentDialog? dialog;

    public SearchPalette(MainWindow shell)
    {
        this.shell = shell;
        query.Id("search-field");
        list.Id("search-results");
        query.TextChanged += (_, _) => Fill();
        query.PreviewKeyDown += OnKey;
        list.IsItemClickEnabled = true;
        list.ItemClick += (_, e) =>
        {
            if (e.ClickedItem is FrameworkElement { Tag: Entry entry }) Activate(entry);
        };
    }

    public void Show()
    {
        if (dialog is not null || shell.Content.XamlRoot is null) return;
        query.Text = "";
        Fill();
        Detach(query);
        Detach(list);
        dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Content = Ui.Column(8, query, list).Width(520),
            CloseButtonText = "Close",
        }.Id("search-palette");
        dialog.Opened += (_, _) => query.Focus(FocusState.Programmatic);
        dialog.Closed += (_, _) => dialog = null;
        _ = dialog.ShowAsync();
    }

    private static void Detach(FrameworkElement element)
    {
        if (element.Parent is Panel panel) panel.Children.Remove(element);
    }

    private IEnumerable<Entry> All()
    {
        foreach (var info in Destinations.All)
        {
            yield return new Entry(info.Title, info.Glyph, $"go-{info.Slug}", () => shell.Navigate(info.Page));
            foreach (var alias in info.Aliases ?? [])
            {
                yield return new Entry($"{alias} (in {info.Title})", info.Glyph, $"go-{info.Slug}-{alias.ToLowerInvariant().Replace(' ', '-')}", () =>
                {
                    shell.Navigate(info.Page);
                    if (info.Page == Destination.Insights) shell.PageOf<InsightsHub>(Destination.Insights).Show(alias);
                });
            }
        }
        yield return new Entry("New shared item", Ui.GlyphAdd, "new-item", () => _ = NewItemDialog.ShowAsync(shell));
        foreach (var item in shell.Model.Shared)
        {
            yield return new Entry($"{item.Title} · {item.Id}", Ui.GlyphBoard, $"item-{item.Id}", () =>
            {
                shell.Navigate(Destination.Shared);
                shell.Open(new AppModel.Selection.Shared(item.Id));
            });
        }
        foreach (var item in shell.Model.Agents)
        {
            yield return new Entry($"{item.Title} · {item.Id}", Ui.GlyphAgent, $"item-{item.Id}", () => shell.Open(new AppModel.Selection.Agent(item.Id)));
        }
    }

    private void Fill()
    {
        var text = query.Text.Trim();
        results = All().Where(entry => text.Length == 0 || entry.Title.Contains(text, StringComparison.CurrentCultureIgnoreCase)).Take(30).ToList();
        if (text.Length > 0)
        {
            results.Add(new Entry($"Search everything for “{text}”", Ui.GlyphSearch, "search-everything", () =>
            {
                shell.Navigate(Destination.Search);
                shell.PageOf<SearchPage>(Destination.Search).Run(text);
            }));
        }
        list.Items.Clear();
        foreach (var entry in results)
        {
            list.Items.Add(Ui.Row(10, Ui.Icon(entry.Glyph, 14, Ui.TextSecondary), Ui.Text(entry.Title)).Id($"palette-{entry.Id}", entry.Title).Also(e => e.Tag = entry));
        }
        if (list.Items.Count > 0) list.SelectedIndex = 0;
    }

    private void OnKey(object sender, KeyRoutedEventArgs e)
    {
        switch (e.Key)
        {
            case VirtualKey.Down:
                list.SelectedIndex = Math.Min(list.Items.Count - 1, list.SelectedIndex + 1);
                e.Handled = true;
                break;
            case VirtualKey.Up:
                list.SelectedIndex = Math.Max(0, list.SelectedIndex - 1);
                e.Handled = true;
                break;
            case VirtualKey.Enter when list.SelectedIndex >= 0 && list.SelectedIndex < results.Count:
                Activate(results[list.SelectedIndex]);
                e.Handled = true;
                break;
        }
    }

    private void Activate(Entry entry)
    {
        dialog?.Hide();
        entry.Activate();
    }
}

public static class Fluent
{
    /// <summary>Runs <paramref name="change"/> on the element and returns it, for building trees inline.</summary>
    public static T Also<T>(this T element, Action<T> change)
    {
        change(element);
        return element;
    }
}
