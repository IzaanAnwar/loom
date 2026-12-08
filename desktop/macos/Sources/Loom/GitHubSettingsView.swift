import AppKit
import SwiftUI

struct GitHubStatus: Decodable {
    let host: String
    let via: String
    let login: String?
    let error: String?
    let clientIDSet: Bool
    let repos: [String]

    enum CodingKeys: String, CodingKey {
        case host, via, login, error, repos
        case clientIDSet = "client_id_set"
    }
}

struct GitHubSignIn: Decodable {
    let userCode: String
    let verificationURI: URL
    let expiresIn: Int
    let interval: Int

    enum CodingKeys: String, CodingKey {
        case interval
        case userCode = "user_code"
        case verificationURI = "verification_uri"
        case expiresIn = "expires_in"
    }
}

private struct GitHubPoll: Decodable {
    let state: String
    let login: String?
    let interval: Int
}

struct GitHubRepo: Decodable, Identifiable {
    let fullName: String
    let `private`: Bool
    let archived: Bool
    let key: String?
    var id: String { fullName }

    enum CodingKeys: String, CodingKey {
        case archived, key
        case `private` = "private"
        case fullName = "full_name"
    }
}

private struct RepoPick: Encodable { let repos: [String] }
private struct PickResult: Decodable {
    struct Added: Decodable { let key: String; let repo: String }
    let added: [Added]
}
private struct Removed: Decodable { let removed: Bool }

@MainActor
@Observable
final class GitHubModel {
    var status: GitHubStatus?
    var signIn: GitHubSignIn?
    var repos: [GitHubRepo] = []
    var picked: Set<String> = []
    var filter = ""
    var message: String?
    var busy = false
    private var waiting: Task<Void, Never>?

    var connected: Bool { status?.via == "api" || status?.via == "gh" }

    var shownRepos: [GitHubRepo] {
        let text = filter.trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? repos : repos.filter { $0.fullName.localizedCaseInsensitiveContains(text) }
    }

    func load(_ client: DesktopClient?) async {
        guard let client else { return }
        do {
            status = try await client.call("github.status")
            if connected { await loadRepos(client) }
        } catch {
            message = error.localizedDescription
        }
    }

    func loadRepos(_ client: DesktopClient) async {
        do {
            repos = try await client.call("github.repos")
        } catch {
            message = error.localizedDescription
        }
    }

    func connect(_ client: DesktopClient?) async {
        guard let client, !busy else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            let code: GitHubSignIn = try await client.call("github.connect.start")
            signIn = code
            NSWorkspace.shared.open(code.verificationURI)
            waiting = Task { await self.wait(client, every: code.interval) }
        } catch {
            message = error.localizedDescription
        }
    }

    private func wait(_ client: DesktopClient, every seconds: Int) async {
        var interval = max(seconds, 1)
        while !Task.isCancelled, signIn != nil {
            try? await Task.sleep(for: .seconds(interval))
            if Task.isCancelled { return }
            do {
                let poll: GitHubPoll = try await client.call("github.connect.poll")
                if poll.state == "connected" {
                    signIn = nil
                    message = poll.login.map { "Signed in as \($0)." }
                    await load(client)
                    return
                }
                interval = max(poll.interval, 1)
            } catch {
                signIn = nil
                message = error.localizedDescription
                return
            }
        }
    }

    func cancelSignIn() {
        waiting?.cancel()
        signIn = nil
    }

    func disconnect(_ client: DesktopClient?) async {
        guard let client, !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let _: Removed = try await client.call("github.disconnect")
            repos = []
            picked = []
            await load(client)
        } catch {
            message = error.localizedDescription
        }
    }

    func addPicked(_ client: DesktopClient?) async {
        guard let client, !busy, !picked.isEmpty else { return }
        busy = true
        defer { busy = false }
        do {
            let result: PickResult = try await client.call(
                "github.repos.pick", arguments: RepoPick(repos: picked.sorted())
            )
            picked = []
            message = result.added.isEmpty
                ? "Those repositories were already added."
                : "Added \(result.added.map(\.repo).joined(separator: ", "))."
            await load(client)
        } catch {
            message = error.localizedDescription
        }
    }
}

struct GitHubSettingsView: View {
    let model: TodayModel
    @State private var github = GitHubModel()

    var body: some View {
        Form {
            Section("Account") { account }
            if let code = github.signIn {
                Section("Sign in on GitHub") { signIn(code) }
            }
            if github.connected {
                Section("Repositories") { repositories }
            }
            if let message = github.message {
                Text(message).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
        .formStyle(.grouped)
        .frame(width: 480, height: 540)
        .task { await github.load(model.client) }
        .onDisappear { github.cancelSignIn() }
    }

    @ViewBuilder private var account: some View {
        if let status = github.status {
            switch status.via {
            case "api":
                LabeledContent("Signed in", value: "\(status.login ?? "") on \(status.host)")
                if let error = status.error { Text(error).foregroundStyle(.red) }
                Button("Disconnect GitHub") { Task { await github.disconnect(model.client) } }
                    .disabled(github.busy)
            case "gh":
                LabeledContent("Using the gh CLI", value: status.login ?? "")
                Text("Connect GitHub so Loom syncs on its own, without the gh CLI.")
                    .foregroundStyle(.secondary)
                connectButton(status)
            default:
                Text("Loom is not connected to \(status.host).")
                if let error = status.error { Text(error).font(.caption).foregroundStyle(.secondary) }
                connectButton(status)
            }
        } else {
            ProgressView().controlSize(.small)
        }
    }

    @ViewBuilder private func connectButton(_ status: GitHubStatus) -> some View {
        Button("Connect GitHub…") { Task { await github.connect(model.client) } }
            .disabled(github.busy || github.signIn != nil || !status.clientIDSet)
        if !status.clientIDSet {
            Text("Set your GitHub OAuth app's client id first: run loom config set gh.client_id <id>.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func signIn(_ code: GitHubSignIn) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Enter this code on the page that opened:")
            Text(code.userCode)
                .font(.system(.title, design: .monospaced).weight(.semibold))
                .textSelection(.enabled)
            HStack {
                Button("Copy Code") {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(code.userCode, forType: .string)
                }
                Link("Open GitHub", destination: code.verificationURI)
                Spacer()
                ProgressView().controlSize(.small)
                Button("Cancel") { github.cancelSignIn() }
            }
        }
    }

    @ViewBuilder private var repositories: some View {
        TextField("Filter", text: $github.filter, prompt: Text("owner/name"))
        if github.repos.isEmpty {
            Text("No repositories yet.").foregroundStyle(.secondary)
        }
        ForEach(github.shownRepos) { repo in
            Toggle(isOn: binding(for: repo)) {
                HStack {
                    Text(repo.fullName)
                    if repo.private { Image(systemName: "lock").foregroundStyle(.secondary).help("Private") }
                    if repo.archived { Text("Archived").font(.caption).foregroundStyle(.secondary) }
                    Spacer()
                    if let key = repo.key { Text(key).font(.caption.monospaced()).foregroundStyle(.secondary) }
                }
            }
            .disabled(repo.key != nil)
        }
        Button(github.picked.isEmpty ? "Add Repositories" : "Add \(github.picked.count) Repositories") {
            Task { await github.addPicked(model.client) }
        }
        .disabled(github.picked.isEmpty || github.busy)
    }

    private func binding(for repo: GitHubRepo) -> Binding<Bool> {
        Binding(
            get: { repo.key != nil || github.picked.contains(repo.fullName) },
            set: { on in
                if on { github.picked.insert(repo.fullName) } else { github.picked.remove(repo.fullName) }
            }
        )
    }
}
