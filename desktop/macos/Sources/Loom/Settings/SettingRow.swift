import AppKit
import SwiftUI

/// One loom setting: its name and what it does on the left, with its default and who changed it; its control and
/// a reset on the right. A change marked with Touch ID asks for it first (loom does the asking).
struct SettingRow: View {
    let row: SettingRowModel
    /// The `settings.list` read the row came from; it reads itself again after a change.
    let data: PageData
    let model: TodayModel
    @State private var draft = ""

    var body: some View {
        HStack(alignment: .center, spacing: 16) {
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
                Text(meta).font(TextStyle.footnote).foregroundStyle(Ink.tertiary).fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            control
            Group {
                if row.isChanged {
                    IconButton("arrow.uturn.backward", help: "Reset to the default (\(row.defaultLine.lowercased()))") { reset() }
                        .accessibilityLabel("Reset \(row.title) to its default")
                } else {
                    Color.clear.accessibilityHidden(true)
                }
            }
            .frame(width: 24)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .frame(minHeight: 44)
        .help("loom setting \(row.key)")
        .onChange(of: row.value, initial: true) { draft = row.shownValue }
    }

    /// Its default, and who changed it and when.
    private var meta: String {
        [row.defaultLine, row.changedLine()].compactMap { $0 }.joined(separator: " · ")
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
                    Button("Save") { save(row.stored(draft)) }
                        .buttonStyle(.secondary)
                        .transition(.opacity)
                }
                TextField(row.title, text: $draft, prompt: Text(row.defaultValue.isEmpty ? "Not set" : row.defaultValue))
                    .textFieldStyle(.roundedBorder)
                    .labelsHidden()
                    .multilineTextAlignment(row.kind == .list || row.kind == .text ? .leading : .trailing)
                    .frame(width: row.kind == .list || row.kind == .text ? 260 : 110)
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

/// A limit only the owner changes, by hand in loom.toml: the app shows it and opens the file, and never writes it.
struct FileSettingRow: View {
    let title: String
    let value: String
    let file: URL?

    var body: some View {
        SettingsLine(title: title, detail: "Set in loom.toml, by hand only: an agent can’t change it from here") {
            Text(value).font(TextStyle.body).monospacedDigit().foregroundStyle(Ink.secondary)
            Button("Edit in loom.toml") { open() }
                .buttonStyle(.secondary)
                .disabled(file == nil)
                .accessibilityLabel("Edit \(title) in loom.toml")
        }
    }

    private func open() {
        guard let file else { return }
        if FileManager.default.fileExists(atPath: file.path) {
            NSWorkspace.shared.open(file)
        } else {
            NSWorkspace.shared.activateFileViewerSelecting([file.deletingLastPathComponent()])
        }
    }
}
