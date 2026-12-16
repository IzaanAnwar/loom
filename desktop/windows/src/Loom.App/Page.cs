using System.Text.Json;
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>One page in the window. It keeps its element and redraws it when the model changes while it shows.</summary>
public abstract class Page(MainWindow shell)
{
    protected MainWindow Shell { get; } = shell;
    protected AppModel Model => Shell.Model;

    public abstract FrameworkElement Element { get; }

    /// <summary>The page came into view.</summary>
    public virtual void Shown() => Render();

    /// <summary>Redraw from the model.</summary>
    public abstract void Render();
}

/// <summary>A page that shows one loom operation's answer (the web board's page, as a desktop operation). It loads
/// when shown and again when loom's record moves while it shows.</summary>
public abstract class RemotePage : Page
{
    private readonly Grid root = new();
    private readonly ContentControl body = new()
    {
        HorizontalContentAlignment = HorizontalAlignment.Stretch,
        VerticalContentAlignment = VerticalAlignment.Stretch,
    };
    private long loadedAt = long.MinValue;
    private bool loading;

    protected RemotePage(MainWindow shell, string id) : base(shell)
    {
        root.Children.Add(body);
        root.Id(id);
    }

    public override FrameworkElement Element => root;

    protected JsonElement? Data { get; private set; }
    protected string? Failure { get; private set; }

    /// <summary>The operation and its arguments this page shows.</summary>
    protected abstract (string Name, object? Args) Source { get; }

    /// <summary>The page drawn from the answer.</summary>
    protected abstract FrameworkElement Build(JsonElement data);

    public override void Shown()
    {
        loadedAt = long.MinValue;
        Render();
    }

    public override void Render()
    {
        if (loadedAt != Model.Cursor && !loading) _ = LoadAsync();
        Draw();
    }

    public async Task LoadAsync()
    {
        loading = true;
        var cursor = Model.Cursor;
        try
        {
            var (name, args) = Source;
            Data = await Model.CallAsync(name, args);
            Failure = null;
        }
        catch (LoomException error)
        {
            Failure = error.Message;
        }
        finally
        {
            loading = false;
            loadedAt = cursor;
        }
        Draw();
    }

    /// <summary>Forget the answer and load again (after an action on this page).</summary>
    protected void Reload()
    {
        loadedAt = long.MinValue;
        _ = LoadAsync();
    }

    protected void Draw()
    {
        if (Data is { } data)
        {
            body.Content = Build(data);
        }
        else if (Failure is { } failure)
        {
            body.Content = Ui.Unavailable(Ui.GlyphWarning, "Loom could not show this page", failure,
                Ui.Button("Try again", Reload)).Id("page-failed");
        }
        else
        {
            body.Content = new ProgressRing { IsActive = true, Width = 32, Height = 32 }.Center();
        }
    }

    /// <summary>A scrolling column with the page's title on top.</summary>
    protected static FrameworkElement Paged(string title, params UIElement?[] parts)
    {
        var column = Ui.Column(18, Ui.Title(title));
        foreach (var part in parts) if (part is not null) column.Children.Add(part);
        column.Padding = new Thickness(24, 20, 24, 24);
        return Ui.Scroll(column);
    }

    /// <summary>A titled list of rows, or a quiet "None" line.</summary>
    protected static FrameworkElement Section(string title, IReadOnlyCollection<UIElement> rows, string empty = "None")
    {
        var column = Ui.Column(2, Ui.Heading(title, rows.Count));
        if (rows.Count == 0) column.Children.Add(Ui.Caption(empty).Margin(8, 0, 0, 0));
        foreach (var row in rows) column.Children.Add(row);
        return column;
    }

    /// <summary>One compact line: title, then quiet facts on the right.</summary>
    protected static FrameworkElement Line(string title, params string?[] facts)
    {
        var right = Ui.Row(12);
        foreach (var fact in facts)
        {
            if (!string.IsNullOrEmpty(fact)) right.Children.Add(Ui.Caption(fact));
        }
        return Ui.Columns("*, auto", Ui.Text(title), right).Margin(8, 4, 8, 4);
    }
}
