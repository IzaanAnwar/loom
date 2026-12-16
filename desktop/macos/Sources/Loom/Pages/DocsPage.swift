// Adapted from loom's web board doc reader (routes/docs); layout after OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import PDFKit
import SwiftUI

/// The doc reader, as `loom doc open`: the documents agents opened, and any allowed local file rendered natively:
/// markdown, code and text, CSV and TSV as a table, images and PDFs. HTML shows as its source and never runs.
struct DocsPage: View {
    let model: TodayModel
    @State private var recent = PageData("docs.recent")
    @State private var path: String?

    var body: some View {
        HSplitView {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Text("Documents").font(.headline)
                    Spacer()
                    Button("Open…", action: choose).help("Open a file from a folder the reader allows")
                }
                .padding(10)
                Divider()
                PageBody(data: recent, title: "Docs") { value in
                    List(selection: $path) {
                        Section("Opened by agents") {
                            if value["docs"].array.isEmpty { Text("No document opened yet").foregroundStyle(.secondary) }
                            ForEach(Array(value["docs"].array.enumerated()), id: \.offset) { _, doc in
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(URL(fileURLWithPath: doc["path"].text).lastPathComponent).lineLimit(1)
                                    HStack {
                                        Text(doc["by"].text).foregroundStyle(.secondary)
                                        if let work = doc["work_id"].string { Text(work).monospaced().foregroundStyle(.secondary) }
                                        Spacer()
                                        Ago(value: doc["opened_at"])
                                    }
                                    .font(.caption)
                                }
                                .tag(doc["path"].text)
                            }
                        }
                        Section("Folders it may show") {
                            ForEach(value["roots"].array.compactMap(\.string), id: \.self) { root in
                                Text(root).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                            }
                        }
                    }
                    .listStyle(.sidebar)
                }
            }
            .frame(minWidth: 240, idealWidth: 290, maxWidth: 380)
            Group {
                if let path {
                    DocsReader(model: model, path: path)
                } else {
                    ContentUnavailableView("Pick a document", systemImage: "doc.text")
                }
            }
            .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)
        }
        .navigationTitle("Docs")
        .keepsFresh(recent, model, every: 30)
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url { path = url.path }
    }
}

private struct DocsReader: View {
    let model: TodayModel
    let path: String
    @State private var data: PageData

    init(model: TodayModel, path: String) {
        self.model = model
        self.path = path
        _data = State(initialValue: PageData("doc.view", args: ["path": .string(path)]))
    }

    var body: some View {
        PageBody(data: data, title: "Docs") { doc in
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(doc["name"].text).font(.headline)
                        Text(doc["dir"].text).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    Text(ByteCountFormatter.string(fromByteCount: Int64(doc["size"].double ?? 0), countStyle: .file)).foregroundStyle(.secondary)
                    Ago(value: doc["modified"])
                    Button("Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: doc["path"].text)]) }
                }
                .padding(12)
                Divider()
                DocsBody(doc: doc)
            }
        }
        .task(id: path) {
            data.args = ["path": .string(path)]
            await data.load(model)
        }
    }
}

private struct DocsBody: View {
    let doc: JSON

    var body: some View {
        let path = doc["path"].text
        switch doc["kind"].string {
        case "markdown":
            ScrollView { MarkdownText(doc["text"].string ?? "").padding(20) }
        case "image":
            ScrollView([.horizontal, .vertical]) {
                if let image = NSImage(contentsOfFile: path) {
                    Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: 1200).padding(20)
                } else {
                    EmptyLine("This image can’t be shown.")
                }
            }
        case "pdf":
            DocsPDF(url: URL(fileURLWithPath: path))
        case "csv", "tsv":
            let rows = doc["rows"].array.map { $0.array.map(\.text) }
            ScrollView([.horizontal, .vertical]) {
                Grid(alignment: .leading, horizontalSpacing: 14, verticalSpacing: 4) {
                    ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                Text(cell).font(index == 0 ? .callout.weight(.semibold) : .callout).lineLimit(2).frame(maxWidth: 260, alignment: .leading)
                            }
                        }
                        if index == 0 { Divider() }
                    }
                }
                .textSelection(.enabled)
                .padding(20)
                if doc["truncated"].bool { Text("Only the first \(rows.count) rows are shown.").foregroundStyle(.secondary).padding(.horizontal, 20) }
            }
        case "html":
            VStack(alignment: .leading, spacing: 6) {
                Label("HTML is shown as its source here: loom never runs a document’s page.", systemImage: "lock")
                    .font(.caption).foregroundStyle(.secondary).padding([.horizontal, .top], 12)
                DocsSource(text: (try? String(contentsOfFile: path, encoding: .utf8)) ?? "")
            }
        default:
            DocsSource(text: doc["text"].string ?? "")
        }
    }
}

private struct DocsSource: View {
    let text: String

    var body: some View {
        ScrollView([.horizontal, .vertical]) {
            Text(text).font(.system(.callout, design: .monospaced)).textSelection(.enabled).padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct DocsPDF: NSViewRepresentable {
    let url: URL

    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.autoScales = true
        view.document = PDFDocument(url: url)
        return view
    }

    func updateNSView(_ view: PDFView, context: Context) {
        if view.document?.documentURL != url { view.document = PDFDocument(url: url) }
    }
}
