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
        PageFrame(title: "Docs") { page }
    }

    private var page: some View {
        HSplitView {
            PageBody(data: recent, title: "the documents") { value in
                List(selection: $path) {
                    let docs = value["docs"].array
                    if docs.isEmpty { Text("Documents agents open show here.").foregroundStyle(.secondary) }
                    ForEach(docs, id: \.["path"]) { doc in
                        let name = URL(fileURLWithPath: doc["path"].text).lastPathComponent
                        VStack(alignment: .leading, spacing: 1) {
                            Text(name).lineLimit(1).truncationMode(.middle)
                            HStack(spacing: 4) {
                                Text(doc["by"].text).lineLimit(1)
                                Spacer(minLength: 4)
                                Ago(value: doc["opened_at"])
                            }
                            .font(.callout).foregroundStyle(.secondary)
                        }
                        .help(doc["path"].text)
                        .tag(doc["path"].text)
                    }
                }
                .listStyle(.sidebar)
            }
            .frame(minWidth: 180, idealWidth: 250, maxWidth: 360)
            Group {
                if let path {
                    DocsReader(model: model, path: path).id(path)
                } else {
                    ContentUnavailableView("Pick a document", systemImage: "doc.text",
                                           description: Text("Or open one from a folder Loom may read."))
                }
            }
            .frame(minWidth: 320, maxWidth: .infinity, maxHeight: .infinity)
            .layoutPriority(1)
        }
        .barTools {
            Button("Open File", systemImage: "folder", action: choose).buttonStyle(.secondary).help(folders)
        }
        .keepsFresh(recent, model, every: 30)
    }

    private var folders: String {
        let roots = recent.value?["roots"].array.compactMap(\.string) ?? []
        return roots.isEmpty ? "Open a file" : "Open a file from a folder Loom may read:\n" + roots.joined(separator: "\n")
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
        PageBody(data: data, title: "this document") { doc in
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    VStack(alignment: .leading, spacing: 1) {
                        Text(doc["name"].text).font(.headline)
                        Text(doc["dir"].text).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer()
                    Text(ByteCountFormatter.string(fromByteCount: Int64(doc["size"].double ?? 0), countStyle: .file)).foregroundStyle(.secondary)
                    Ago(value: doc["modified"])
                    IconButton("magnifyingglass", help: "Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: doc["path"].text)]) }
                }
                .padding(12)
                Divider()
                DocsBody(doc: doc)
            }
        }
        .task { await data.load(model) }
    }
}

private struct DocsBody: View {
    let doc: JSON

    var body: some View {
        let path = doc["path"].text
        switch doc["kind"].string {
        case "markdown":
            PageScroll(width: 800) { MarkdownText(doc["text"].string ?? "") }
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
