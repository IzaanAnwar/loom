// Application start, adapted from OpenBoard's App.cs (MIT). See THIRD_PARTY_NOTICES.md.
using Loom.Core;
using Microsoft.UI.Xaml;
using Microsoft.UI.Xaml.Controls;
using Microsoft.UI.Xaml.Markup;
using Microsoft.UI.Xaml.XamlTypeInfo;

namespace Loom.App;

public sealed class App : Application, IXamlMetadataProvider
{
    private readonly XamlControlsXamlMetaDataProvider provider = new();
    private MainWindow? window;

    public App()
    {
        UnhandledException += (_, e) =>
        {
            Program.Log($"unhandled: {e.Exception}");
            if (window is not null)
            {
                e.Handled = true;
                window.ShowError(e.Exception.Message);
            }
        };
    }

    public IXamlType GetXamlType(Type type) => provider.GetXamlType(type);
    public IXamlType GetXamlType(string fullName) => provider.GetXamlType(fullName);
    public XmlnsDefinition[] GetXmlnsDefinitions() => provider.GetXmlnsDefinitions();

    protected override void OnLaunched(LaunchActivatedEventArgs args)
    {
        Resources.MergedDictionaries.Add(new XamlControlsResources());
        Ui.AccentColor = new Windows.UI.ViewManagement.UISettings().GetColorValue(Windows.UI.ViewManagement.UIColorType.Accent);
        DesktopCore core;
        try
        {
            if (Program.LaunchError is { } launchError) throw new LoomException(launchError);
            core = DesktopCore.Open(Program.Launch);
        }
        catch (Exception error) when (error is LoomException or DllNotFoundException or EntryPointNotFoundException)
        {
            Program.Log($"open failed: {error.Message}");
            var failed = new Window { Title = "Loom", SystemBackdrop = new Microsoft.UI.Xaml.Media.MicaBackdrop() };
            failed.Content = new Grid
            {
                Children = { Ui.Unavailable(Ui.GlyphWarning, "Can’t open Loom", error.Message).Id("open-failed") },
            };
            failed.Activate();
            return;
        }
        window = new MainWindow(new AppModel(core));
        window.Activate();
        Program.Log("window shown");
        if (!Program.Launch.Pinned)
        {
            // The window is up: this version started well, so its trial ends and older versions go.
            Program.Installed?.Confirm();
            ProtocolRegistration.Ensure(Program.Installed?.Launcher ?? Environment.ProcessPath);
        }
        if (ItemLink.FromArguments(Program.Arguments) is { } shared)
        {
            window.Navigate(Destination.Shared);
            window.Open(new AppModel.Selection.Shared(shared));
        }
    }
}
