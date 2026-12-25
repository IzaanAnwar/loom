import AppKit
import SwiftUI

/// The width of every setting's control column, so fields and switches share one edge and one width.
enum SettingColumn {
    static let width: CGFloat = 220
}

/// One loom setting: its name and what it does on the left, its control on the right. A changed one says who
/// changed it and its default, with a reset beside them. A change marked with Touch ID asks for it first (loom asks).
/// A list is edited one entry per row, as System Settings tables are.
struct SettingRow: View {
    let row: SettingRowModel
    /// The `settings.list` read the row came from; it reads itself again after a change.
    let data: PageData
    let model: TodayModel
    /// What is in force while the setting is empty, when loom falls back to something else.
    var inForce: String?
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 16) {
                words.frame(maxWidth: .infinity, alignment: .leading)
                if !row.editsAsList {
                    control.frame(width: SettingColumn.width, alignment: .trailing)
                }
            }
            if row.editsAsList {
                ListEditor(title: row.title, entries: row.entries) { save(SettingList.joined($0)) }
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(minHeight: 44)
        .help("loom setting \(row.key)")
        .onChange(of: row.value, initial: true) { draft = row.shownValue }
    }

    private var words: some View {
        VStack(alignment: .leading, spacing: 3) {
            HStack(spacing: 6) {
                Text(row.title).font(TextStyle.body).foregroundStyle(Ink.label)
                if row.needsProof {
                    Image(systemName: "touchid")
                        .foregroundStyle(Ink.secondary)
                        .help("Changing it asks for your Touch ID")
                        .accessibilityLabel("Asks for Touch ID")
                }
            }
            if !row.detail.isEmpty {
                Text(row.detail).font(TextStyle.detail).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if let changed = row.changedLine() {
                HStack(spacing: 8) {
                    Text(changed).font(TextStyle.footnote).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
                    Button(row.resetTitle) { reset() }
                        .buttonStyle(.quietLink)
                        .font(TextStyle.footnote)
                        .accessibilityLabel("\(row.resetTitle): \(row.title)")
                }
            } else if let inForce, row.value.isEmpty {
                Text(inForce).font(TextStyle.footnote).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder
    private var control: some View {
        if row.kind == .flag {
            Toggle(row.title, isOn: Binding(get: { row.isOn }, set: { save(SettingRowModel.flagValue($0)) }))
                .labelsHidden()
                .toggleStyle(.switch)
                .controlSize(.small)
                .accessibilityLabel(row.title)
        } else {
            HStack(spacing: 8) {
                if draft != row.shownValue {
                    Button("Save") { save(row.stored(draft)) }.buttonStyle(.secondary).transition(.opacity)
                }
                TextField(row.title, text: $draft, prompt: Text(row.defaultValue.isEmpty ? "Not set" : row.defaultValue))
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .multilineTextAlignment(row.kind == .text ? .leading : .trailing)
                    // A long path keeps its start and its end; the whole value is in the tooltip.
                    .truncationMode(.middle)
                    .help(row.shownValue.isEmpty ? "loom setting \(row.key)" : row.shownValue)
                    .onSubmit { save(row.stored(draft)) }
                    .onExitCommand { draft = row.shownValue }
                    .accessibilityLabel(row.title)
                    .accessibilityValue(row.spokenValue)
            }
            .motion(Motion.hover, value: draft != row.shownValue)
        }
    }

    private func save(_ value: String) {
        Task { await data.act(model, .settingsSet, ["key": .string(row.key), "value": .string(value)], done: "\(row.title): saved") }
    }

    private func reset() {
        Task { await data.act(model, .settingsSet, ["key": .string(row.key), "value": .null], done: "\(row.title): back to the default") }
    }
}

/// A list setting's entries, one per row with a remove button, and a field to add more.
struct ListEditor: View {
    let title: String
    let entries: [String]
    let save: ([String]) -> Void
    @State private var adding = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if entries.isEmpty {
                Text("None yet").font(TextStyle.callout).foregroundStyle(Ink.tertiary).padding(.horizontal, 10).padding(.vertical, 7)
            }
            ForEach(Array(entries.enumerated()), id: \.offset) { index, entry in
                HStack(spacing: 8) {
                    Text(entry).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.middle)
                        .textSelection(.enabled)
                    Spacer(minLength: 8)
                    IconButton("minus.circle", help: "Remove \(entry)") { save(entries.filter { $0 != entry }) }
                        .accessibilityLabel("Remove \(entry) from \(title)")
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                if index < entries.count - 1 { Rectangle().fill(Ink.line).frame(height: 1).padding(.leading, 10) }
            }
            Rectangle().fill(Ink.line).frame(height: 1)
            HStack(spacing: 8) {
                TextField("Add to \(title)", text: $adding, prompt: Text("Add, comma-separated"))
                    .textFieldStyle(.plain)
                    .onSubmit { add() }
                    .accessibilityLabel("Add to \(title)")
                Button("Add") { add() }
                    .buttonStyle(.secondary)
                    .disabled(SettingList.adding(adding, to: entries) == entries)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 6)
        }
        .background(RoundedRectangle(cornerRadius: Radius.control, style: .continuous).fill(Ink.fill))
        .overlay(RoundedRectangle(cornerRadius: Radius.control, style: .continuous).strokeBorder(Ink.line))
    }

    private func add() {
        let next = SettingList.adding(adding, to: entries)
        guard next != entries else { return }
        save(next)
        adding = ""
    }
}

/// Rows of loom settings under one heading; nothing when none is given.
struct SettingRows: View {
    let title: String?
    var note: String?
    let rows: [SettingRowModel]
    let data: PageData
    let model: TodayModel

    var body: some View {
        if !rows.isEmpty {
            SettingsGroup(title: title, note: note) {
                ForEach(rows) { row in SettingRow(row: row, data: data, model: model) }
            }
        }
    }
}

/// Opens loom.toml in the app the Mac opens .toml files with, else in TextEdit; reveals its folder when it is missing.
enum ConfigFile {
    static func open(_ file: URL?) {
        guard let file else { return }
        guard FileManager.default.fileExists(atPath: file.path) else {
            NSWorkspace.shared.activateFileViewerSelecting([file.deletingLastPathComponent()])
            return
        }
        let editor = NSWorkspace.shared.urlForApplication(toOpen: file)
            ?? NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.apple.TextEdit")
        guard let editor else { NSWorkspace.shared.activateFileViewerSelecting([file]); return }
        NSWorkspace.shared.open([file], withApplicationAt: editor, configuration: NSWorkspace.OpenConfiguration())
    }
}
