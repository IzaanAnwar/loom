// The item sheet's fields, adapted from OpenBoard's TaskSheet.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>Edits a shared item's title, description, assignee, parent and labels (shared.edit). Only changed fields
/// are sent; each joins the item's history. The stage is not editable: it comes from facts.</summary>
public static class EditDialog
{
    public static async Task ShowAsync(MainWindow shell, SharedCard item)
    {
        if (shell.Content.XamlRoot is null) return;
        await shell.Model.LoadTeammatesAsync();
        var title = new TextBox { Header = "Title", Text = item.Title }.Id("edit-title");
        var body = new TextBox { Header = "Description", Text = item.Body, AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 100 }.Id("edit-body");
        var assignee = new ComboBox { Header = "Assignee", HorizontalAlignment = HorizontalAlignment.Stretch }.Id("edit-assignee");
        assignee.Items.Add(new ComboBoxItem { Content = "Nobody", Tag = "" });
        foreach (var person in shell.Model.Teammates) assignee.Items.Add(new ComboBoxItem { Content = person.Label, Tag = person.Id });
        if (item.Assignee is { } current && shell.Model.Teammates.All(p => p.Id != current)) assignee.Items.Add(new ComboBoxItem { Content = current, Tag = current });
        assignee.SelectedItem = assignee.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == (item.Assignee ?? "")) ?? assignee.Items[0];
        var parent = new ComboBox { Header = "Parent", HorizontalAlignment = HorizontalAlignment.Stretch }.Id("edit-parent");
        parent.Items.Add(new ComboBoxItem { Content = "None", Tag = "" });
        foreach (var other in shell.Model.Shared.Where(c => c.Id != item.Id && c.IsOpen)) parent.Items.Add(new ComboBoxItem { Content = other.Title, Tag = other.Id });
        parent.SelectedItem = parent.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == (item.Parent ?? "")) ?? parent.Items[0];
        var space = new ComboBox { Header = "Space", HorizontalAlignment = HorizontalAlignment.Stretch }.Id("edit-space");
        space.Items.Add(new ComboBoxItem { Content = "No space", Tag = "" });
        foreach (var each in shell.Model.Spaces) space.Items.Add(new ComboBoxItem { Content = each.Name, Tag = each.Key });
        if (item.Repo is { } repo && shell.Model.Spaces.All(s => s.Key != repo)) space.Items.Add(new ComboBoxItem { Content = repo, Tag = repo });
        space.SelectedItem = space.Items.OfType<ComboBoxItem>().FirstOrDefault(i => (string)i.Tag == (item.Repo ?? "")) ?? space.Items[0];
        var labels = new TextBox { Header = "Labels (comma separated)", Text = string.Join(", ", item.Labels) }.Id("edit-labels");
        var error = Ui.Prose("", Ui.Critical);
        var dialog = new ContentDialog
        {
            XamlRoot = shell.Content.XamlRoot,
            Title = "Edit shared item",
            Content = Ui.Scroll(Ui.Column(12, title, body, assignee, parent, space, labels, error).Width(440)),
            PrimaryButtonText = "Save",
            CloseButtonText = "Cancel",
            DefaultButton = ContentDialogButton.Primary,
        }.Id("edit-sheet");
        dialog.PrimaryButtonClick += async (_, e) =>
        {
            var deferral = e.GetDeferral();
            var changes = SharedEdit.Changes(item, title.Text, body.Text, Tag(assignee), Tag(parent), labels.Text, Tag(space), repoShown: true);
            if (changes.Count > 0 && !await shell.Model.EditSharedAsync(item.Id, changes))
            {
                error.Text = shell.Model.Error ?? "Loom could not save the item.";
                e.Cancel = true;
            }
            deferral.Complete();
        };
        await dialog.ShowAsync();
    }

    private static string? Tag(ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string is { Length: > 0 } value ? value : null;
}
