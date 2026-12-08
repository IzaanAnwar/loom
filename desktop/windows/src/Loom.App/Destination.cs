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
    Decisions,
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
    public sealed record Info(Destination Page, string Title, string Glyph, Section Section, VirtualKey? Key, string Slug);

    public static readonly IReadOnlyList<Info> All =
    [
        new(Destination.Today, "Today", Ui.GlyphToday, Section.Boards, VirtualKey.Number1, "today"),
        new(Destination.Shared, "Shared board", Ui.GlyphBoard, Section.Boards, VirtualKey.Number2, "shared"),
        new(Destination.Agent, "Agent board", Ui.GlyphAgent, Section.Boards, VirtualKey.Number3, "agent"),
        new(Destination.Overview, "Overview", Ui.GlyphOverview, Section.Workspace, VirtualKey.Number4, "overview"),
        new(Destination.Modules, "Modules", "\uE7B8", Section.Workspace, null, "modules"),
        new(Destination.Labels, "Labels", "\uE8EC", Section.Workspace, null, "labels"),
        new(Destination.Archive, "Archive", "\uE7B8", Section.Workspace, null, "archive"),
        new(Destination.Decisions, "Needs you", Ui.GlyphDecision, Section.Team, VirtualKey.Number5, "decisions"),
        new(Destination.Room, "Room", Ui.GlyphRoom, Section.Team, VirtualKey.Number6, "room"),
        new(Destination.Runs, "Agents and runs", Ui.GlyphRuns, Section.Team, VirtualKey.Number7, "runs"),
        new(Destination.Roadmap, "Roadmap", Ui.GlyphRoadmap, Section.Workspace, null, "roadmap"),
        new(Destination.Insights, "Insights", Ui.GlyphInsights, Section.Workspace, null, "insights"),
        new(Destination.Releases, "Releases", Ui.GlyphReleases, Section.Workspace, null, "releases"),
        new(Destination.Reviews, "Reviews", Ui.GlyphReviews, Section.Workspace, null, "reviews"),
        new(Destination.Learning, "Rules and learning", Ui.GlyphLearning, Section.Workspace, null, "learning"),
        new(Destination.Feed, "Feed", "\uE8FD", Section.Team, VirtualKey.Number8, "feed"),
        new(Destination.Docs, "Docs", Ui.GlyphDocs, Section.Workspace, null, "docs"),
        new(Destination.Search, "Search", Ui.GlyphSearch, Section.Workspace, null, "search"),
        new(Destination.Settings, "Settings", Ui.GlyphSettings, Section.Workspace, null, "settings"),
    ];

    public static Info Of(Destination page) => All.First(info => info.Page == page);

    public static string Title(Section section) => section switch
    {
        Section.Boards => "Boards",
        Section.Workspace => "Workspace",
        _ => "Team",
    };
}
