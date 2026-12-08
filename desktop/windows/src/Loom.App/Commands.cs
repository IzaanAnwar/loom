// The one table of commands, adapted from OpenBoard's Commands.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Input;
using Windows.System;

namespace Loom.App;

/// <summary>Every command of the menu bar and its keyboard shortcut, as the Mac app's Actions.swift: File, View,
/// Navigate, Space and Item. The Mac's Cmd is Ctrl here, Opt+Cmd is Ctrl+Alt.</summary>
public static class Commands
{
    public sealed record Command(string Menu, string Id, string Title, VirtualKey? Key, VirtualKeyModifiers Modifiers, Action Run);

    private const VirtualKeyModifiers Ctrl = VirtualKeyModifiers.Control;
    private const VirtualKeyModifiers CtrlShift = VirtualKeyModifiers.Control | VirtualKeyModifiers.Shift;
    private const VirtualKeyModifiers CtrlAlt = VirtualKeyModifiers.Control | VirtualKeyModifiers.Menu;
    private const VirtualKey Comma = (VirtualKey)188;
    private const VirtualKey OpenBracket = (VirtualKey)219;
    private const VirtualKey CloseBracket = (VirtualKey)221;

    public static IReadOnlyList<string> Menus { get; } = ["File", "View", "Navigate", "Space", "Item"];

    public static List<Command> All(MainWindow shell)
    {
        var model = shell.Model;
        BoardItem? Selected() => model.Selected switch
        {
            AppModel.Selection.Shared shared => model.SharedItems.FirstOrDefault(i => i.Id == shared.Id),
            AppModel.Selection.Agent agent => model.AgentItems.FirstOrDefault(i => i.Id == agent.Id),
            _ => null,
        };
        void WithItem(Action<BoardItem> act)
        {
            if (Selected() is { } item) act(item);
        }
        var list = new List<Command>
        {
            new("File", "new", "New shared item…", VirtualKey.N, Ctrl, () => _ = NewItemDialog.ShowAsync(shell)),
            new("File", "refresh", "Refresh", VirtualKey.R, Ctrl, () => _ = model.RefreshAsync()),
            new("File", "settings", "Settings", Comma, Ctrl, () => shell.Navigate(Destination.Settings)),
            new("View", "search", "Search or run a command…", VirtualKey.K, Ctrl, shell.ShowPalette),
            new("View", "sidebar", "Show or hide the sidebar", VirtualKey.S, Ctrl, shell.ToggleSidebar),
            new("View", "layout", "Switch board and list", VirtualKey.L, Ctrl, shell.SwitchLayout),
            new("View", "filters", "Clear filters", VirtualKey.F, CtrlShift, model.ClearFilters),
            new("View", "density", "Compact or comfortable cards", VirtualKey.D, CtrlAlt, () => shell.ToggleView(compact: true)),
            new("View", "cards", "Solid or glass cards", VirtualKey.G, Ctrl, () => shell.ToggleView(compact: false)),
        };
        foreach (var info in Destinations.All)
        {
            list.Add(new("Navigate", $"page-{info.Slug}", info.Title, info.Key, info.Key is null ? VirtualKeyModifiers.None : Ctrl, () => shell.Navigate(info.Page)));
        }
        list.Add(new("Space", "space-all", "Every space", VirtualKey.Number0, CtrlAlt, () => model.ShowSpace(null)));
        list.Add(new("Space", "space-next", "Next space", VirtualKey.Right, CtrlAlt, () => model.ShowAdjacentSpace(1)));
        list.Add(new("Space", "space-previous", "Previous space", VirtualKey.Left, CtrlAlt, () => model.ShowAdjacentSpace(-1)));
        list.Add(new("Space", "space-theme", "Edit space theme…", VirtualKey.T, CtrlAlt, shell.EditSpaceTheme));
        foreach (var space in model.Spaces)
        {
            list.Add(new("Space", $"space-{space.Key}", space.Name, null, VirtualKeyModifiers.None, () => model.ShowSpace(space.Key)));
        }
        list.Add(new("Item", "item-rename", "Rename…", VirtualKey.R, CtrlShift, () => WithItem(i => _ = ItemMenu.Rename(shell, i))));
        list.Add(new("Item", "item-next", "Move to next lane", CloseBracket, Ctrl, () => _ = model.MoveSelectedAsync(1)));
        list.Add(new("Item", "item-previous", "Move to previous lane", OpenBracket, Ctrl, () => _ = model.MoveSelectedAsync(-1)));
        foreach (var lane in BoardItem.Lanes)
        {
            list.Add(new("Item", $"item-plan-{lane}", $"Plan for {lane.Capitalized()}", null, VirtualKeyModifiers.None, () => WithItem(i => _ = model.PlanAsync(i, lane))));
        }
        list.Add(new("Item", "item-copy", "Copy link or ID", VirtualKey.C, CtrlShift, () => WithItem(i =>
            BoardPage.Copy(model.Shared.FirstOrDefault(c => c.Id == i.Id)?.Link ?? i.Id))));
        list.Add(new("Item", "item-archive", "Archive or restore", VirtualKey.Delete, Ctrl, () => WithItem(i =>
        {
            if (i.Kind == BoardItem.Kinds.Shared) _ = model.ArchiveAsync(i.Id, !i.IsArchived);
        })));
        list.Add(new("Item", "item-close", "Close item", VirtualKey.Escape, VirtualKeyModifiers.None, () => model.Select(null)));
        return list;
    }

    /// <summary>The menu bar, rebuilt when the spaces change.</summary>
    public static void Fill(MenuBar bar, MainWindow shell)
    {
        bar.Items.Clear();
        var commands = All(shell);
        foreach (var menu in Menus)
        {
            var item = new MenuBarItem { Title = menu }.Id($"menu-{menu.ToLowerInvariant()}");
            foreach (var command in commands.Where(c => c.Menu == menu))
            {
                var entry = new MenuFlyoutItem { Text = command.Title }.Id($"command-{command.Id}");
                if (command.Key is { } key)
                {
                    entry.KeyboardAcceleratorTextOverride = Label(key, command.Modifiers);
                }
                entry.Click += (_, _) => command.Run();
                item.Items.Add(entry);
            }
            bar.Items.Add(item);
        }
    }

    /// <summary>Every shortcut, on the window's root, once.</summary>
    public static void Register(UIElement root, MainWindow shell)
    {
        foreach (var command in All(shell))
        {
            if (command.Key is not { } key) continue;
            var accelerator = new KeyboardAccelerator { Key = key, Modifiers = command.Modifiers };
            accelerator.Invoked += (_, e) =>
            {
                // Escape and Delete belong to a text box while one has focus.
                if (command.Modifiers == VirtualKeyModifiers.None && shell.TextHasFocus) return;
                e.Handled = true;
                command.Run();
            };
            root.KeyboardAccelerators.Add(accelerator);
        }
        // Ctrl+0 opens Today, as Cmd+0 on the Mac.
        var today = new KeyboardAccelerator { Key = VirtualKey.Number0, Modifiers = Ctrl };
        today.Invoked += (_, e) => { e.Handled = true; shell.Navigate(Destination.Today); };
        root.KeyboardAccelerators.Add(today);
    }

    private static string Label(VirtualKey key, VirtualKeyModifiers modifiers)
    {
        var parts = new List<string>();
        if (modifiers.HasFlag(VirtualKeyModifiers.Control)) parts.Add("Ctrl");
        if (modifiers.HasFlag(VirtualKeyModifiers.Menu)) parts.Add("Alt");
        if (modifiers.HasFlag(VirtualKeyModifiers.Shift)) parts.Add("Shift");
        parts.Add(key switch
        {
            Comma => ",",
            OpenBracket => "[",
            CloseBracket => "]",
            >= VirtualKey.Number0 and <= VirtualKey.Number9 => ((int)key - (int)VirtualKey.Number0).ToString(System.Globalization.CultureInfo.InvariantCulture),
            VirtualKey.Right => "→",
            VirtualKey.Left => "←",
            VirtualKey.Escape => "Esc",
            VirtualKey.Delete => "Del",
            _ => key.ToString(),
        });
        return string.Join("+", parts);
    }
}
