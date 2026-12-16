// The new item sheet, adapted from OpenBoard's TaskSheet.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;

namespace Loom.App;

/// <summary>Ctrl+N: a new shared item on the hub, with an assignee, a parent and a plan. Its stage comes from facts.</summary>
public static class NewItemDialog
{
    private static bool open;

    public static async Task ShowAsync(MainWindow shell)
    {
        if (open || shell.Content.XamlRoot is null) return;
        open = true;
        try
        {
            await shell.Model.LoadTeammatesAsync();
            var title = new TextBox { Header = "Title" }.Id("sheet-title");
            var assignee = new ComboBox { Header = "Assignee", HorizontalAlignment = HorizontalAlignment.Stretch }.Id("sheet-assignee");
            assignee.Items.Add(new ComboBoxItem { Content = "Nobody", Tag = "" });
            foreach (var person in shell.Model.Teammates) assignee.Items.Add(new ComboBoxItem { Content = person.Label, Tag = person.Id });
            assignee.SelectedIndex = 0;
            var parent = new ComboBox { Header = "Parent", HorizontalAlignment = HorizontalAlignment.Stretch }.Id("sheet-parent");
            parent.Items.Add(new ComboBoxItem { Content = "None", Tag = "" });
            foreach (var item in shell.Model.Shared.Where(card => card.IsOpen)) parent.Items.Add(new ComboBoxItem { Content = item.Title, Tag = item.Id });
            parent.SelectedIndex = 0;
            var plan = new Segmented("sheet-plan", ["Now", "Next", "Later"]);
            var notes = new TextBox { Header = "Description", AcceptsReturn = true, TextWrapping = TextWrapping.Wrap, MinHeight = 90 }.Id("sheet-notes");
            var error = Ui.Prose("", Ui.Critical);
            var dialog = new ContentDialog
            {
                XamlRoot = shell.Content.XamlRoot,
                Title = "New shared item",
                Content = Ui.Column(12, title, assignee, parent, Ui.Column(4, Ui.Caption("Plan"), plan.Element), notes, error).Width(420),
                PrimaryButtonText = "Create",
                CloseButtonText = "Cancel",
                DefaultButton = ContentDialogButton.Primary,
                IsPrimaryButtonEnabled = false,
            }.Id("new-item-sheet");
            title.TextChanged += (_, _) => dialog.IsPrimaryButtonEnabled = title.Text.Trim().Length > 0;
            dialog.PrimaryButtonClick += async (_, e) =>
            {
                var deferral = e.GetDeferral();
                var tag = (ComboBox box) => (box.SelectedItem as ComboBoxItem)?.Tag as string is { Length: > 0 } value ? value : null;
                var created = await shell.Model.NewItemAsync(title.Text, notes.Text, tag(assignee), tag(parent), plan.Value.ToLowerInvariant());
                if (!created)
                {
                    error.Text = shell.Model.Error ?? "Loom could not create the item.";
                    e.Cancel = true;
                }
                else
                {
                    shell.Navigate(Destination.Shared);
                }
                deferral.Complete();
            };
            await dialog.ShowAsync();
        }
        finally
        {
            open = false;
        }
    }
}
