import PDFKit
import SwiftUI

/// The doc reader, as `loom doc open`: the documents agents opened on the left, newest first, and the one picked on
/// the right, drawn natively: markdown, code and text, CSV and TSV as a table, images and PDFs. HTML shows as its
/// source and never runs.
struct DocsPage: View {
    let model: TodayModel
    @State private var recent = PageData(.docsRecent)
    @State private var docs: [OpenedDoc] = []
    /// The document the reader shows, and the one the list marks: the mark moves on the click, the reader once the
    /// document is read (at most half a second), so the old one stays until the new one can draw.
    @State private var path: String?
    @State private var picked: String?

    var body: some View {
        PageFrame(title: "Docs", subtitle: path.map { URL(fileURLWithPath: $0).lastPathComponent }) {
            Button("Open File", systemImage: "folder", action: choose).buttonStyle(.secondary).help(folders)
        } content: {
            PageBody(data: recent, title: "the documents") { _ in
                if docs.isEmpty {
                    EmptyState(symbol: "doc.text", title: "No documents yet",
                               detail: "Plans and reports an agent opens for you with loom doc open show here, newest first.") {
                        Button("Open a File…", action: choose).buttonStyle(.secondary)
                    }
                } else {
                    HStack(spacing: 0) {
                        DocsList(docs: docs, path: picked ?? path, enters: model.shell.pageKeys, pick: open)
                            .listPane()
                        Group {
                            if let path { DocsReader(model: model, path: path).id(path).transition(.pageEnter) }
                        }
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                    }
                    .onAppear { if path == nil { path = docs.first?.path; picked = path } }
                }
            }
        }
        .onChange(of: recent.revision, initial: true) { docs = OpenedDoc.list(recent.value?["docs"].array ?? []) }
        .keepsFresh(recent, model, every: 30)
        .onChange(of: model.documentRequest, initial: true) { _, requested in
            guard let requested else { return }
            path = requested
            model.documentRequest = nil
        }
    }

    private func open(_ next: String) {
        guard next != picked else { return }
        picked = next
        Task { @MainActor in
            if let doc = await PageData.readAhead(model, .docView, args: ["path": .string(next)]) { await DocsBody.prepare(doc) }
            guard picked == next else { return }
            withMotion(Motion.page) { path = next }
        }
    }

    private var folders: String {
        let roots = recent.value?["roots"].array.compactMap(\.string) ?? []
        return roots.isEmpty ? "Open a file" : "Open a file from a folder loom may read:\n" + roots.joined(separator: "\n")
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        if panel.runModal() == .OK, let url = panel.url { open(url.path) }
    }
}

/// A document an agent opened, as its row shows it: made once per answer, not on every draw.
struct OpenedDoc: Identifiable, Hashable {
    let path: String
    /// The file's name, with its folder when that says more ("item-870 / proof.md") or when another document has the
    /// same name.
    let name: String
    let by: String
    let openedAt: Date?
    var id: String { path }

    /// Each document once, at its latest opening, newest first.
    static func list(_ docs: [JSON]) -> [OpenedDoc] {
        var seen = Set<String>()
        let newest = docs.filter { seen.insert($0["path"].text).inserted }
        let counts = Dictionary(grouping: newest) { URL(fileURLWithPath: $0["path"].text).lastPathComponent }.mapValues(\.count)
        return newest.map { doc in
            let url = URL(fileURLWithPath: doc["path"].text)
            let file = url.lastPathComponent
            let generic = ["README.md", "proof.md", "index.md", "plan.md"].contains(file)
            return OpenedDoc(path: doc["path"].text, name: generic || (counts[file] ?? 0) > 1 ? "\(url.deletingLastPathComponent().lastPathComponent) / \(file)" : file,
                             by: doc["by"].string ?? "", openedAt: doc["opened_at"].date)
        }
    }

    var symbol: String {
        switch URL(fileURLWithPath: path).pathExtension.lowercased() {
        case "md", "markdown", "txt": "doc.text"
        case "csv", "tsv": "tablecells"
        case "png", "jpg", "jpeg", "gif", "heic", "webp": "photo"
        case "pdf": "doc.richtext"
        case "html", "htm": "chevron.left.forwardslash.chevron.right"
        default: "doc"
        }
    }
}

/// The documents agents opened, newest first: the file's name, who opened it and when.
private struct DocsList: View {
    let docs: [OpenedDoc]
    let path: String?
    /// Return or → in the sidebar: the keyboard moves into this list.
    let enters: Int
    let pick: (String) -> Void

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: 1) {
                    SectionLabel("Opened for you", top: 4)
                    ForEach(docs) { doc in
                        DocRow(doc: doc, isOn: path == doc.path, pick: pick).equatable().id(doc.path)
                    }
                }
                .padding(.horizontal, 10)
                .padding(.top, 8)
                .padding(.bottom, 20)
            }
            .scrollIndicators(.never)
            .keyList(docs.map(\.path), current: path, label: "Documents", enters: enters, pick: pick)
            .onChange(of: path) { if let path { reader.scrollTo(path) } }
        }
    }
}

/// One document in the list. Equal while its document and its mark are, so moving the mark redraws two rows.
private struct DocRow: View, Equatable {
    let doc: OpenedDoc
    let isOn: Bool
    let pick: (String) -> Void

    static func == (a: Self, b: Self) -> Bool { a.doc == b.doc && a.isOn == b.isOn }

    var body: some View {
        Button { pick(doc.path) } label: {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: doc.symbol).font(Glyph.row).foregroundStyle(Ink.secondary).frame(width: 18).padding(.top, 1)
                VStack(alignment: .leading, spacing: 2) {
                    Text(doc.name).font(TextStyle.body).foregroundStyle(Ink.label).lineLimit(1).truncationMode(.middle)
                    HStack(spacing: 4) {
                        Text(doc.by)
                        if !doc.by.isEmpty, doc.openedAt != nil { Text("·") }
                        if let at = doc.openedAt { Text(age(at)) }
                    }
                    .font(TextStyle.detail).foregroundStyle(Ink.tertiary).lineLimit(1)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 7)
            .contentShape(Rectangle())
        }
        .buttonStyle(.row(selected: isOn))
        .help(doc.path)
        .accessibilityLabel("\(doc.name), opened by \(doc.by)")
        .accessibilityAddTraits(isOn ? .isSelected : [])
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
        _data = State(initialValue: PageData(.docView, args: ["path": .string(path)], answered: model))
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
                Text(doc["name"].text).font(TextStyle.headline).foregroundStyle(Ink.label).lineLimit(1)
                HStack(spacing: 6) {
                    // Home as ~, as Finder and Terminal say it; a long path loses its middle, never its ends.
                    Text((doc["dir"].text as NSString).abbreviatingWithTildeInPath).lineLimit(1).truncationMode(.middle)
                    if let size = doc["size"].double { Text("· \(ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file))").fixedSize() }
                    if let changed = doc["modified"].date { Text("· changed \(age(changed))").fixedSize() }
                }
                .font(TextStyle.detail).foregroundStyle(Ink.tertiary)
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

    /// Makes a document's text ready to show before the page swaps to it.
    static func prepare(_ doc: JSON) async {
        switch doc["kind"].string {
        case "markdown": await ReaderAhead.prepare(doc["text"].string ?? "", folder: folder(doc))
        case "csv", "tsv", "image", "pdf", "html": break
        default: await ReaderAhead.prepare(doc["text"].string ?? "", folder: nil, isPlain: true)
        }
    }

    private static func folder(_ doc: JSON) -> URL {
        URL(fileURLWithPath: doc["dir"].string ?? (doc["path"].text as NSString).deletingLastPathComponent)
    }

    var body: some View {
        let path = doc["path"].text
        switch doc["kind"].string {
        case "markdown":
            MarkdownReader(source: doc["text"].string ?? "", folder: Self.folder(doc))
        case "image":
            DocsImage(url: URL(fileURLWithPath: path))
        case "pdf":
            DocsPDF(url: URL(fileURLWithPath: path))
        case "csv", "tsv":
            DocsTable(doc: doc)
        case "html":
            VStack(alignment: .leading, spacing: 0) {
                Label("HTML shows as its source here: loom never runs a document’s page.", systemImage: "lock")
                    .font(TextStyle.callout).foregroundStyle(Ink.secondary).padding(.horizontal, 24).padding(.top, 14)
                DocsFileText(url: URL(fileURLWithPath: path))
            }
        default:
            MarkdownReader(source: doc["text"].string ?? "", folder: nil, isPlain: true)
        }
    }
}

/// A CSV or TSV in AppKit's table, which asks for only the cells on screen: a file of thousands of rows opens as fast
/// as a short one. Its columns are sized once from their text off the main thread and can be resized; picked rows
/// copy as tab-separated lines.
private struct DocsTable: View {
    let doc: JSON
    @State private var sheet: Sheet?

    var body: some View {
        Group {
            if let sheet {
                VStack(alignment: .leading, spacing: 0) {
                    SheetTable(sheet: sheet)
                    if sheet.isCut {
                        Text("The first \(sheet.rows.count) rows.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
                            .padding(.horizontal, 24).padding(.vertical, 8)
                    }
                }
            } else {
                LoadingMark()
            }
        }
        .task(id: doc["path"].text) { sheet = await Sheet.make(doc["rows"], isCut: doc["truncated"].bool) }
    }
}

/// A table's cells, read once from the file's answer.
private nonisolated struct Sheet: Sendable {
    let head: [String]
    let rows: [[String]]
    /// Each column as wide as its widest cell, at most `widest`.
    let widths: [CGFloat]
    let isCut: Bool

    static let widest: CGFloat = 320
    /// The cells' type: a document's, as the reader sets the cells of a markdown table.
    static var font: NSFont { MarkdownStyle.font(MarkdownStyle.documentSize) }

    func cell(_ row: Int, _ column: Int) -> String { column < rows[row].count ? rows[row][column] : "" }

    @concurrent static func make(_ json: JSON, isCut: Bool) async -> Sheet? {
        let lines = json.array.map { $0.array.map(\.text) }
        guard let head = lines.first else { return nil }
        let font = [NSAttributedString.Key.font: Self.font]
        let widths = (0..<(lines.map(\.count).max() ?? 0)).map { column in
            let widest = lines.lazy.map { (column < $0.count ? $0[column] : "") as NSString }.map { $0.size(withAttributes: font).width }.max() ?? 0
            return min(Self.widest, ceil(widest) + 16)
        }
        return Sheet(head: head, rows: Array(lines.dropFirst()), widths: widths, isCut: isCut)
    }
}

/// The reader reads a document once, and another document is another reader, so the table is made once.
private struct SheetTable: NSViewRepresentable {
    let sheet: Sheet

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.documentView = SheetView(sheet)
        scroll.hasVerticalScroller = true
        scroll.hasHorizontalScroller = true
        scroll.autohidesScrollers = true
        scroll.drawsBackground = false
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {}
}

/// A sheet in AppKit's table: it asks for the cells on screen and no others, and copies its picked rows as
/// tab-separated lines.
private final class SheetView: NSTableView, NSTableViewDataSource, NSTableViewDelegate {
    private let sheet: Sheet
    private static let cell = NSUserInterfaceItemIdentifier("cell")

    init(_ sheet: Sheet) {
        self.sheet = sheet
        super.init(frame: .zero)
        style = .inset
        usesAlternatingRowBackgroundColors = true
        allowsMultipleSelection = true
        columnAutoresizingStyle = .noColumnAutoresizing
        for (index, title) in sheet.head.enumerated() {
            let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("\(index)"))
            column.title = title
            column.width = index < sheet.widths.count ? sheet.widths[index] : Sheet.widest
            column.minWidth = 48
            addTableColumn(column)
        }
        dataSource = self
        delegate = self
    }

    required init?(coder: NSCoder) { nil }

    func numberOfRows(in tableView: NSTableView) -> Int { sheet.rows.count }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        guard let column = tableColumn.flatMap({ Int($0.identifier.rawValue) }) else { return nil }
        let field = makeView(withIdentifier: Self.cell, owner: nil) as? NSTextField ?? {
            let field = NSTextField(labelWithString: "")
            field.identifier = Self.cell
            field.lineBreakMode = .byTruncatingTail
            field.font = Sheet.font
            return field
        }()
        field.stringValue = sheet.cell(row, column)
        field.toolTip = field.stringValue
        return field
    }

    @objc func copy(_ sender: Any?) {
        guard !selectedRowIndexes.isEmpty else { return }
        let lines = selectedRowIndexes.map { sheet.rows[$0].joined(separator: "\t") }
        Pasteboard.copy(lines.joined(separator: "\n"))
    }
}

/// A text file read off the main thread, then shown as plain text in the reader, which lays out only what is on
/// screen: a multi-megabyte log opens like a short note.
private struct DocsFileText: View {
    let url: URL
    @State private var text: String?

    var body: some View {
        Group {
            if let text { MarkdownReader(source: text, folder: nil, isPlain: true) } else { LoadingMark() }
        }
        .task(id: url) { text = await Self.read(url) }
    }

    @concurrent private static func read(_ url: URL) async -> String { (try? String(contentsOf: url, encoding: .utf8)) ?? "" }
}

/// A picture, decoded off the main thread at the size it can be drawn.
private struct DocsImage: View {
    let url: URL
    /// The picture once read: nil while it is read, .some(nil) when it can't be.
    @State private var image: CGImage??

    var body: some View {
        Group {
            switch image {
            case .some(.some(let image)):
                ScrollView([.horizontal, .vertical]) {
                    Image(image, scale: 2, label: Text(url.lastPathComponent))
                        .resizable()
                        .scaledToFit()
                        .frame(maxWidth: min(1200, CGFloat(image.width) / 2))
                        .padding(24)
                }
            case .some(.none):
                EmptyState(symbol: "photo", title: "This image can’t be shown", detail: "loom could not read it as a picture.")
            case .none:
                LoadingMark()
            }
        }
        .task(id: url) { image = .some(await Markdown.pixelsLater(url.path, in: nil, width: 1200)) }
    }
}

private struct DocsPDF: NSViewRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> PDFView {
        let view = PDFView()
        view.delegate = context.coordinator
        view.autoScales = true
        return view
    }

    func updateNSView(_ view: PDFView, context: Context) {
        context.coordinator.openURL = context.environment.openURL
        context.coordinator.show(url, in: view)
    }

    /// A PDF's links go through the window's link action, as every other link does.
    @MainActor final class Coordinator: NSObject, PDFViewDelegate {
        var openURL: OpenURLAction?
        private var shown: URL?

        /// The PDF is read off the main thread and shown once it is in.
        func show(_ url: URL, in view: PDFView) {
            guard url != shown else { return }
            shown = url
            Task { [weak view] in
                let document = await Self.read(url)
                guard self.shown == url else { return }
                view?.document = document
            }
        }

        @concurrent private static func read(_ url: URL) async -> sending PDFDocument? { PDFDocument(url: url) }

        func pdfViewWillClick(onLink sender: PDFView, with url: URL) {
            openURL?(url)
        }
    }
}
