// Sidebar destinations, adapted from OpenBoard's sidebar sections (MIT). See THIRD_PARTY_NOTICES.md.
using Windows.System;

namespace Loom.App;

/// <summary>Every page the sidebar, the keyboard and Ctrl+K can open, in the Mac app's order (PageRegistry.swift).</summary>
public enum Destination
{
    Today,
    Shared,
    Agent,
    Overview,
    Modules,
    Labels,
    Archive,
    Room,
    Runs,
    Roadmap,
    Insights,
    Releases,
    Reviews,
    Learning,
    Feed,
    Docs,
    Search,
    Settings,
}

public enum Section { Boards, Workspace, Team }

public static class Destinations
{
    /// <summary>A page: whether the sidebar lists it as one of the five places, and the old names Ctrl+K finds it by.
    /// Pages that are not places are folded into one (Board's list and filters, Agents' sessions, Insights' tabs) and
    /// open from Ctrl+K or from inside that place.</summary>
    public sealed record Info(Destination Page, string Title, string Glyph, Section Section, VirtualKey? Key, string Slug,
        bool Place = false, string[]? Aliases = null);

    public static readonly IReadOnlyList<Info> All =
    [
        new(Destination.Today, "Today", Ui.GlyphToday, Section.Boards, VirtualKey.Number1, "today", true, ["Needs you", "Decisions", "Home", "Now"]),
        new(Destination.Shared, "Board", Ui.GlyphBoard, Section.Boards, VirtualKey.Number2, "shared", true, ["Shared board", "Plan"]),
        new(Destination.Agent, "Agents", Ui.GlyphAgent, Section.Boards, VirtualKey.Number3, "agent", true, ["Agent board"]),
        new(Destination.Room, "Room", Ui.GlyphRoom, Section.Team, VirtualKey.Number4, "room", true, ["Chat", "Messages", "Threads", "Secrets"]),
        new(Destination.Insights, "Insights", Ui.GlyphInsights, Section.Workspace, VirtualKey.Number5, "insights", true, ["KPIs", "Quality", "Team"]),
        new(Destination.Overview, "Overview", Ui.GlyphOverview, Section.Workspace, null, "overview"),
        new(Destination.Modules, "Modules", "\uE7B8", Section.Workspace, null, "modules"),
        new(Destination.Labels, "Labels", "\uE8EC", Section.Workspace, null, "labels"),
        new(Destination.Archive, "Archive", "\uE7B8", Section.Workspace, null, "archive"),
        new(Destination.Runs, "Sessions and runs", Ui.GlyphRuns, Section.Team, null, "runs", false, ["Runs", "Coordination", "Capacity"]),
        new(Destination.Roadmap, "Roadmap", Ui.GlyphRoadmap, Section.Workspace, null, "roadmap"),
        new(Destination.Releases, "Releases", Ui.GlyphReleases, Section.Workspace, null, "releases"),
        new(Destination.Reviews, "Reviews", Ui.GlyphReviews, Section.Workspace, null, "reviews"),
        new(Destination.Learning, "Rules and learning", Ui.GlyphLearning, Section.Workspace, null, "learning", false, ["Learning", "Rules", "Mistakes"]),
        new(Destination.Feed, "Feed", "\uE8FD", Section.Team, null, "feed"),
        new(Destination.Docs, "Docs", Ui.GlyphDocs, Section.Workspace, null, "docs"),
        new(Destination.Search, "Search everything", Ui.GlyphSearch, Section.Workspace, null, "search"),
        new(Destination.Settings, "Settings", Ui.GlyphSettings, Section.Workspace, null, "settings"),
    ];

    /// <summary>The five places, in sidebar order.</summary>
    public static IEnumerable<Info> Places => All.Where(info => info.Place);

    public static Info Of(Destination page) => All.First(info => info.Page == page);
}
