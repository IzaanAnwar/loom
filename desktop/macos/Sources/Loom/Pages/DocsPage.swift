// Adapted from loom's web board doc reader (routes/docs); layout after OpenBoard (MIT). See THIRD_PARTY_NOTICES.md.
import PDFKit
import SwiftUI

/// The doc reader, as `loom doc open`: the documents agents opened on the left, newest first, and the one picked on
/// the right, drawn natively: markdown, code and text, CSV and TSV as a table, images and PDFs. HTML shows as its
/// source and never runs.
struct DocsPage: View {
    let model: TodayModel
    @State private var recent = PageData("docs.recent")
    @State private var path: String?

    var body: some View {
        PageFrame(title: "Docs", subtitle: path.map { URL(fileURLWithPath: $0).lastPathComponent }) {
            Button("Open File", systemImage: "folder", action: choose).buttonStyle(.secondary).help(folders)
        } content: {
            PageBody(data: recent, title: "the documents") { value in
                let docs = value["docs"].array
                if docs.isEmpty {
                    EmptyState(symbol: "doc.text", title: "No documents yet",
                               detail: "Plans and reports an agent opens for you with loom doc open show here, newest first.") {
                        Button("Open a File…", action: choose).buttonStyle(.secondary)
                    }
                } else {
                    HStack(spacing: 0) {
                        DocsList(docs: docs, path: path) { next in withMotion(Motion.page) { path = next } }
                            .frame(width: 264)
                            .overlay(alignment: .trailing) { Rectangle().fill(Ink.line).frame(width: 1) }
                        Group {
                            if let path { DocsReader(model: model, path: path).id(path).transition(.pageEnter) }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .onAppear { if path == nil { path = docs.first?["path"].string } }
                }
            }
        }
        .keepsFresh(recent, model, every: 30)
        .onChange(of: model.documentRequest, initial: true) { _, requested in
            guard let requested else { return }
            path = requested
            model.documentRequest = nil
        }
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

/// The documents agents opened, newest first: the file's name, who opened it and when.
private struct DocsList: View {
    let docs: [JSON]
    let path: String?
    let pick: (String) -> Void

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 1) {
                SectionLabel("Opened for you", top: 4)
                ForEach(docs, id: \.["path"]) { doc in
                    let file = doc["path"].text
                    let url = URL(fileURLWithPath: file)
                    Button { pick(file) } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Image(systemName: Self.symbol(url.pathExtension)).font(.system(size: 13)).foregroundStyle(Ink.secondary).frame(width: 18).padding(.top, 1)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(Self.title(url)).font(.system(size: 13)).foregroundStyle(Ink.label).fadesOut()
                                HStack(spacing: 4) {
                                    Text(doc["by"].string ?? "")
                                    if doc["by"].string != nil, doc["opened_at"].date != nil { Text("·") }
                                    if let at = doc["opened_at"].date { Text(at, format: .relative(presentation: .named)) }
                                }
                                .font(.system(size: 11.5)).foregroundStyle(Ink.tertiary).lineLimit(1)
                            }
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 7)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.row(selected: path == file, scale: 0.985))
                    .help(file)
                    .accessibilityLabel("\(Self.title(url)), opened by \(doc["by"].text)")
                    .accessibilityAddTraits(path == file ? .isSelected : [])
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 20)
        }
        .scrollIndicators(.never)
    }

    /// A report's name says more with its folder: "cer-870 / proof.md".
    static func title(_ url: URL) -> String {
        let name = url.lastPathComponent
        let folder = url.deletingLastPathComponent().lastPathComponent
        return ["README.md", "proof.md", "index.md", "plan.md"].contains(name) ? "\(folder) / \(name)" : name
    }

    static func symbol(_ ext: String) -> String {
        switch ext.lowercased() {
        case "md", "markdown", "txt": "doc.text"
        case "csv", "tsv": "tablecells"
        case "png", "jpg", "jpeg", "gif", "heic", "webp": "photo"
        case "pdf": "doc.richtext"
        case "html", "htm": "chevron.left.forwardslash.chevron.right"
        default: "doc"
        }
    }
}

/// One document: its name and folder over it, then its content at a width that reads well.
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
            DocsBody(doc: doc)
                .pinnedHeader { head(doc) }
        }
        .task { await data.load(model) }
    }

    private func head(_ doc: JSON) -> some View {
        HStack(spacing: 10) {
            VStack(alignment: .leading, spacing: 2) {
                Text(doc["name"].text).font(.system(size: 13, weight: .semibold)).foregroundStyle(Ink.label).lineLimit(1)
                HStack(spacing: 6) {
                    Text(doc["dir"].text).lineLimit(1).truncationMode(.middle)
                    if let size = doc["size"].double { Text("· \(ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file))").fixedSize() }
                    if let changed = doc["modified"].date { Text("· changed \(changed.formatted(.relative(presentation: .named)))").fixedSize() }
                }
                .font(.system(size: 11.5)).foregroundStyle(Ink.tertiary)
            }
            Spacer(minLength: 12)
            CopyButton(help: "Copy the path") { doc["path"].text }
            IconButton("folder", help: "Show in Finder") { NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: doc["path"].text)]) }
        }
        .padding(.leading, 24)
        .padding(.trailing, 14)
        .frame(maxHeight: .infinity)
        .background(Ink.window)
        .overlay(alignment: .bottom) { Rectangle().fill(Ink.line).frame(height: 1) }
    }
}

private struct DocsBody: View {
    let doc: JSON

    var body: some View {
        let path = doc["path"].text
        switch doc["kind"].string {
        case "markdown":
            MarkdownReader(source: doc["text"].string ?? "", folder: URL(fileURLWithPath: doc["dir"].string ?? (path as NSString).deletingLastPathComponent))
        case "image":
            ScrollView([.horizontal, .vertical]) {
                if let image = NSImage(contentsOfFile: path) {
                    Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: 1200).padding(24)
                } else {
                    EmptyState(symbol: "photo", title: "This image can’t be shown", detail: "Loom could not read it as a picture.")
                }
            }
        case "pdf":
            DocsPDF(url: URL(fileURLWithPath: path))
        case "csv", "tsv":
            let rows = doc["rows"].array.map { $0.array.map(\.text) }
            ScrollView([.horizontal, .vertical]) {
                VStack(alignment: .leading, spacing: 8) {
                    Grid(alignment: .leading, horizontalSpacing: 18, verticalSpacing: 0) {
                        ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                            GridRow {
                                ForEach(Array(row.enumerated()), id: \.offset) { _, cell in
                                    Text(cell).font(.system(size: 12, weight: index == 0 ? .semibold : .regular))
                                        .foregroundStyle(index == 0 ? Ink.secondary : Ink.label)
                                        .lineLimit(2).frame(maxWidth: 260, alignment: .leading).padding(.vertical, 6)
                                }
                            }
                            if index == 0 { Rectangle().fill(Ink.line).frame(height: 1).gridCellUnsizedAxes(.horizontal) }
                        }
                    }
                    .textSelection(.enabled)
                    if doc["truncated"].bool { Text("The first \(rows.count) rows.").font(TextStyle.callout).foregroundStyle(Ink.tertiary) }
                }
                .padding(24)
            }
        case "html":
            VStack(alignment: .leading, spacing: 0) {
                Label("HTML shows as its source here: loom never runs a document’s page.", systemImage: "lock")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary).padding(.horizontal, 24).padding(.top, 14)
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
            Text(text).font(.system(size: 12, design: .monospaced)).foregroundStyle(Ink.label).lineSpacing(3).textSelection(.enabled)
                .padding(24)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

private struct DocsPDF: NSViewRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.delegate = context.coordinator
        view.autoScales = true
        view.document = PDFDocument(url: url)
        return view
    }

    func updateNSView(_ view: PDFView, context: Context) {
        context.coordinator.openURL = context.environment.openURL
        if view.document?.documentURL != url { view.document = PDFDocument(url: url) }
    }

    /// A PDF's links go through the window's link action, as every other link does.
    @MainActor final class Coordinator: NSObject, PDFViewDelegate {
        var openURL: OpenURLAction?

        func pdfViewWillClick(onLink sender: PDFView, with url: URL) {
            openURL?(url)
        }
    }
}
