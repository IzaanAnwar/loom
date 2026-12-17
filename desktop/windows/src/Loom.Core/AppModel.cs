// State and actions, adapted from OpenBoard's AppModel (MIT). See THIRD_PARTY_NOTICES.md.
using System.Text.Json;

namespace Loom.Core;

/// <summary>
/// The app's state over one <see cref="DesktopCore"/>, the same model the Mac app keeps (TodayModel.swift): Today,
/// the shared and agent boards, the selected item, and every action. Awaits resume on the caller's synchronization
/// context, so on the UI thread <see cref="Changed"/> fires there too.
/// </summary>
public sealed class AppModel
{
    public enum AgentFilter { Active, Done }

    public abstract record Selection
    {
        public sealed record Shared(string Id) : Selection;
        public sealed record Agent(string Id) : Selection;
    }

    private readonly DesktopCore core;
    private readonly TimeSpan pollEvery;

    public AppModel(DesktopCore core, TimeSpan? pollEvery = null)
    {
        this.core = core;
        this.pollEvery = pollEvery ?? TimeSpan.FromMilliseconds(350);
    }

    public DesktopCore Core => core;
    public TodaySnapshot? Today { get; private set; }
    public List<SharedCard> Shared { get; private set; } = [];
    public string? SharedError { get; private set; }
    public List<AgentCard> Agents { get; private set; } = [];
    public List<LiveSession> LiveSessions { get; private set; } = [];
    public Builders? Builders { get; private set; }
    /// <summary>Today's in-flight limit per person and the ship window, from the app's settings.</summary>
    public int FlightLimit { get; set; } = 4;
    public int ShipDays { get; set; } = 2;
    /// <summary>What the last action did, shown briefly.</summary>
    public string? Notice { get; set; }
    public AgentFilter AgentsShown { get; private set; } = AgentFilter.Active;
    public List<Teammate> Teammates { get; private set; } = [];
    public Selection? Selected { get; private set; }
    public AgentDetail? AgentDetail { get; private set; }
    public string? Error { get; set; }
    public List<Space> Spaces { get; private set; } = [];
    public BoardFilter Filter { get; } = new();
    public List<LinkedWork> Links { get; private set; } = [];

    /// <summary>Every card on both boards, in one shape for lanes, filters and progress.</summary>
    public IEnumerable<BoardItem> SharedItems => Shared.Select(BoardItem.From);
    public IEnumerable<BoardItem> AgentItems => Agents.Select(BoardItem.From);
    public Space? CurrentSpace => Spaces.FirstOrDefault(s => s.Key == Filter.SpaceKey);
    private readonly HashSet<string> acting = [];

    /// <summary>Whether an action on this ask, item or message is still running. Only that one waits for it.</summary>
    public bool IsActingOn(string id) => acting.Contains(id);

    /// <summary>The loom sequence the app has applied; pages that cache answers reload when it moves.</summary>
    public long Cursor { get; private set; } = -1;

    /// <summary>Raised after any change of state; the window redraws what shows it.</summary>
    public event Action? Changed;

    public SharedCard? SelectedShared =>
        Selected is Selection.Shared shared ? Shared.FirstOrDefault(card => card.Id == shared.Id) : null;

    private void Notify() => Changed?.Invoke();

    /// <summary>How long after a failed read the app tries again.</summary>
    private static readonly TimeSpan RetryEvery = TimeSpan.FromSeconds(3);

    /// <summary>Loads everything, then follows loom's changes until <paramref name="stop"/> is cancelled. A failed read
    /// is said and tried again.</summary>
    public async Task WatchAsync(CancellationToken stop)
    {
        while (!stop.IsCancellationRequested)
        {
            try
            {
                Cursor = (await core.PollAsync(-1)).NextSeq;
                await RefreshAsync();
                while (!stop.IsCancellationRequested)
                {
                    await Task.Delay(pollEvery, stop);
                    var previous = Cursor;
                    var refresh = false;
                    ChangePage page;
                    do
                    {
                        page = await core.PollAsync(Cursor);
                        Cursor = page.NextSeq;
                        refresh |= page.Changed;
                    } while (page.HasMore);
                    if (refresh || Cursor != previous) await RefreshAsync();
                }
            }
            catch (OperationCanceledException)
            {
                return;
            }
            catch (LoomException error)
            {
                Error = error.Message;
                Notify();
                await Task.Delay(RetryEvery, stop).ContinueWith(_ => { }, TaskScheduler.Default);
            }
        }
    }

    public async Task RefreshAsync()
    {
        try
        {
            Today = await core.CallAsync<TodaySnapshot>("today.get", new { flight_limit = FlightLimit, ship_days = ShipDays });
            var board = await core.CallAsync<AgentBoard>("agent.list", new { done = AgentsShown == AgentFilter.Done });
            Agents = board.Items;
            LiveSessions = board.Sessions;
            Builders = board.Builders;
            Error = null;
            if (Spaces.Count == 0) await LoadSpacesAsync();
        }
        catch (LoomException error)
        {
            Error = error.Message;
        }
        await ReloadSharedAsync(notify: false);
        Notify();
    }

    public async Task ReloadSharedAsync(bool notify = true)
    {
        try
        {
            Shared = await core.CallAsync<List<SharedCard>>("shared.list");
            SharedError = null;
        }
        catch (LoomException error)
        {
            SharedError = error.Message;
        }
        if (notify) Notify();
    }

    public void ShowAgents(AgentFilter filter)
    {
        if (filter == AgentsShown) return;
        AgentsShown = filter;
        Agents = [];
        Notify();
        _ = RefreshAsync();
    }

    public async Task LoadTeammatesAsync()
    {
        try
        {
            Teammates = await core.CallAsync<List<Teammate>>("team.list");
        }
        catch (LoomException error)
        {
            Error = error.Message;
        }
        Notify();
    }

    public void Select(Selection? selection)
    {
        Selected = selection;
        AgentDetail = null;
        Links = [];
        Notify();
        if (selection is Selection.Agent agent) _ = LoadAgentAsync(agent);
        if (selection is Selection.Shared shared) _ = LoadLinksAsync(shared);
    }

    private async Task LoadLinksAsync(Selection.Shared shared)
    {
        try
        {
            var links = await core.CallAsync<List<LinkedWork>>("shared.links", new { id = shared.Id });
            if (Selected == shared) Links = links;
        }
        catch (LoomException)
        {
            // An item from before links were kept, or an older core: the panel shows its parts instead.
        }
        Notify();
    }

    public async Task LoadSpacesAsync()
    {
        try
        {
            Spaces = await core.CallAsync<List<Space>>("spaces.list");
        }
        catch (LoomException)
        {
            Spaces = [];
        }
    }

    /// <summary>Shows one space (a repo), or every space with null.</summary>
    public void ShowSpace(string? key)
    {
        Filter.SpaceKey = key;
        Notify();
    }

    public void ShowAdjacentSpace(int offset) => ShowSpace(Filter.Adjacent(Spaces, offset));

    /// <summary>A filter changed in place (the board's filter menu).</summary>
    public void FiltersChanged() => Notify();

    public void ClearFilters()
    {
        Filter.Clear();
        Notify();
    }

    /// <summary>Edits a shared item's fields; a null value clears assignee, parent or repo. Each change joins its history.</summary>
    public async Task<bool> EditSharedAsync(string id, IReadOnlyDictionary<string, object?> fields)
    {
        var args = new Dictionary<string, object?>(fields) { ["id"] = id };
        return await ActAsync(async () =>
        {
            await core.CallAsync<SharedCard>("shared.edit", args);
            _ = ReloadSharedAsync();
        });
    }

    public Task<bool> ArchiveAsync(string id, bool archived) => ActAsync(async () =>
    {
        await core.CallAsync<SharedCard>("shared.archive", new { id, archived });
        _ = ReloadSharedAsync();
    });

    public Task<bool> RenameAgentAsync(string id, string title) => ActAsync(async () =>
    {
        await core.CallAsync("agent.edit", new { id, title = title.Trim() });
        _ = RefreshAsync();
    });

    /// <summary>Moves an agent item before another or to the end of a plan lane; never a stage.</summary>
    public Task<bool> OrderAgentAsync(string id, string? before, string horizon) => ActAsync(async () =>
    {
        if (id == before) return;
        await core.CallAsync("agent.order", new { id, before, horizon });
        _ = RefreshAsync();
    });

    /// <summary>Moves the selected item one plan lane left or right.</summary>
    public async Task MoveSelectedAsync(int offset)
    {
        var item = Selected switch
        {
            Selection.Shared shared => SharedItems.FirstOrDefault(i => i.Id == shared.Id),
            Selection.Agent agent => AgentItems.FirstOrDefault(i => i.Id == agent.Id),
            _ => null,
        };
        if (item is null || BoardItem.MovedLane(item.Lane, offset) is not { } lane) return;
        await PlanAsync(item, lane);
    }

    public Task PlanAsync(BoardItem item, string lane) =>
        item.Kind == BoardItem.Kinds.Shared ? OrderAsync(item.Id, null, lane) : OrderAgentAsync(item.Id, null, lane);

    private async Task<bool> ActAsync(Func<Task> act)
    {
        try
        {
            await act();
            return true;
        }
        catch (LoomException error)
        {
            Error = error.Message;
            return false;
        }
        finally
        {
            Notify();
        }
    }

    private async Task LoadAgentAsync(Selection.Agent agent)
    {
        try
        {
            var detail = await core.CallAsync<AgentDetail>("agent.get", new { id = agent.Id });
            if (Selected == agent) AgentDetail = detail;
        }
        catch (LoomException error)
        {
            Error = error.Message;
        }
        Notify();
    }

    /// <summary>Runs a page operation (explain, done, drop, a room reply); true once loom took it. The rest is read
    /// again behind it.</summary>
    public async Task<bool> ActAsync(string operation, object args, string? done = null)
    {
        var on = ActsOn(operation, args);
        if (!acting.Add(on))
        {
            Notice = "Still saving your last change to it";
            Notify();
            return false;
        }
        Notify();
        try
        {
            await core.CallAsync(operation, args);
            Notice = done;
            return true;
        }
        catch (LoomException error)
        {
            Error = error.Message;
            return false;
        }
        finally
        {
            acting.Remove(on);
            Notify();
            _ = RefreshAsync();
        }
    }

    /// <summary>What an action is on: a plan's decision, an item or ask, the message it replies to, or itself.</summary>
    private static string ActsOn(string operation, object args)
    {
        var sent = JsonSerializer.SerializeToElement(args);
        foreach (var field in new[] { "decision", "id", "reply_to" })
        {
            if (sent.TryGetProperty(field, out var value) && value.ValueKind == JsonValueKind.String) return value.GetString()!;
        }
        return operation;
    }

    /// <summary>Answers a decision. A gate or an owner setting shows Windows Hello with loom's own words first; loom
    /// records the answer only when the owner passes it.</summary>
    public async Task<bool> AnswerAsync(string id, string answer)
    {
        if (!acting.Add(id)) return false;
        Notify();
        try
        {
            await core.CallAsync("decision.answer", new { id, answer });
            return true;
        }
        catch (LoomException error)
        {
            Error = error.Message;
            return false;
        }
        finally
        {
            acting.Remove(id);
            await RefreshAsync();
        }
    }

    public async Task<bool> NewItemAsync(string title, string body, string? assignee, string? parent, string horizon)
    {
        if (!acting.Add("shared.create")) return false;
        Notify();
        try
        {
            var item = await core.CallAsync<SharedCard>("shared.create",
                new SharedDraft(title.Trim(), body, parent, assignee, [], horizon));
            await ReloadSharedAsync(notify: false);
            Selected = new Selection.Shared(item.Id);
            return true;
        }
        catch (LoomException error)
        {
            Error = error.Message;
            return false;
        }
        finally
        {
            acting.Remove("shared.create");
            Notify();
        }
    }

    /// <summary>Moves a shared card before another, or to the end of a plan. Order and plan only, never a stage.</summary>
    public async Task OrderAsync(string id, string? before, string horizon)
    {
        if (id == before) return;
        try
        {
            await core.CallAsync<SharedCard>("shared.order", new SharedOrder(id, before, horizon));
            _ = ReloadSharedAsync();
        }
        catch (LoomException error)
        {
            SharedError = error.Message;
        }
        Notify();
    }

    public async Task<string> SetSettingAsync(string key, string value)
    {
        if (!acting.Add(key)) return "This setting is still being saved.";
        try
        {
            await core.CallAsync("settings.set", new { key, value });
            return "Setting applied.";
        }
        catch (LoomException error)
        {
            return error.Message;
        }
        finally
        {
            acting.Remove(key);
            Notify();
        }
    }

    /// <summary>Any named operation, for the pages (loom/fixtures/contract/operations.json).</summary>
    public Task<JsonElement> CallAsync(string name, object? args = null) => core.CallAsync(name, args);

    public Task<T> CallAsync<T>(string name, object? args = null) => core.CallAsync<T>(name, args);
}
