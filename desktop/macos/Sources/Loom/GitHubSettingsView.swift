import AppKit
import SwiftUI

nonisolated struct GitHubStatus: Decodable, Sendable {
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

nonisolated struct GitHubSignIn: Decodable, Sendable {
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

private nonisolated struct GitHubPoll: Decodable, Sendable {
    let state: String
    let login: String?
    let interval: Int
}

nonisolated struct GitHubRepo: Decodable, Identifiable, Sendable {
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

private nonisolated struct RepoPick: Encodable, Sendable { let repos: [String] }
private nonisolated struct PickResult: Decodable, Sendable {
    nonisolated struct Added: Decodable, Sendable { let key: String; let repo: String }
    let added: [Added]
}
private nonisolated struct Removed: Decodable, Sendable { let removed: Bool }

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

    func load(_ client: (any LoomCalls)?) async {
        guard let client else { return }
        do {
            status = try await client.call(.githubStatus)
            if connected { await loadRepos(client) }
        } catch {
            message = error.localizedDescription
        }
    }

    func loadRepos(_ client: any LoomCalls) async {
        do {
            repos = try await client.call(.githubRepos)
        } catch {
            message = error.localizedDescription
        }
    }

    func connect(_ client: (any LoomCalls)?) async {
        guard let client, !busy else { return }
        busy = true
        message = nil
        defer { busy = false }
        do {
            let code: GitHubSignIn = try await client.call(.githubConnectStart)
            signIn = code
            LinkPolicy.openWeb(code.verificationURI)
            waiting = Task { await self.wait(client, every: code.interval) }
        } catch {
            message = error.localizedDescription
        }
    }

    private func wait(_ client: any LoomCalls, every seconds: Int) async {
        var interval = max(seconds, 1)
        while !Task.isCancelled, signIn != nil {
            try? await Task.sleep(for: .seconds(interval))
            if Task.isCancelled { return }
            do {
                let poll: GitHubPoll = try await client.call(.githubConnectPoll)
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

    func disconnect(_ client: (any LoomCalls)?) async {
        guard let client, !busy else { return }
        busy = true
        defer { busy = false }
        do {
            let _: Removed = try await client.call(.githubDisconnect)
            repos = []
            picked = []
            await load(client)
        } catch {
            message = error.localizedDescription
        }
    }

    func addPicked(_ client: (any LoomCalls)?) async {
        guard let client, !busy, !picked.isEmpty else { return }
        busy = true
        defer { busy = false }
        do {
            let result: PickResult = try await client.call(
                .githubReposPick, arguments: RepoPick(repos: picked.sorted())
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

struct GitHubSettingsView<More: View>: View {
    let model: TodayModel
    /// loom's GitHub settings, under the account and repos.
    @ViewBuilder var more: () -> More
    @State private var github = GitHubModel()

    var body: some View {
        SettingsPane(title: SettingsSection.github.title, lead: "loom reads pull requests, checks and releases from GitHub for the repos you add.") {
            SettingsGroup(title: "Account", note: github.message) { account }
            if let code = github.signIn { signIn(code) }
            if github.connected { repositories }
            more()
        }
        .task { await github.load(model.client) }
        .onDisappear { github.cancelSignIn() }
    }

    @ViewBuilder private var account: some View {
        if let status = github.status {
            switch status.via {
            case "api":
                SettingsLine(title: "Signed in as \(status.login ?? "you")", detail: status.error ?? "On \(status.host). loom syncs by itself.") {
                    ActionButton("Disconnect") { await github.disconnect(model.client) }.buttonStyle(.secondary)
                }
            case "gh":
                SettingsLine(title: "Using the gh command as \(status.login ?? "you")",
                             detail: "Connect GitHub so loom syncs on its own, without the gh command.") { connectButton(status) }
            default:
                SettingsLine(title: "Not connected to \(status.host)", detail: status.error) { connectButton(status) }
            }
            if !status.clientIDSet, status.via != "api" {
                SettingsLine(title: "Set your GitHub app’s client id first", detail: "Run loom config set gh.client_id <id> in a terminal.") { EmptyView() }
            }
        } else {
            SettingsLine(title: "Checking GitHub") { LoadingMark().frame(width: 20, height: 20) }
        }
    }

    private func connectButton(_ status: GitHubStatus) -> some View {
        ActionButton("Connect GitHub…") { await github.connect(model.client) }
            .buttonStyle(.primary)
            .off(github.signIn != nil ? "Finish signing in on GitHub first" : !status.clientIDSet ? "Set the client id first" : nil)
    }

    private func signIn(_ code: GitHubSignIn) -> some View {
        SettingsGroup(title: "Sign in on GitHub", note: "Enter the code on the page that opened. loom waits for GitHub and finishes by itself.") {
            HStack(spacing: 12) {
                Text(code.userCode)
                    .font(TextStyle.codeDisplay)
                    .tracking(2)
                    .foregroundStyle(Ink.label)
                    .textSelection(.enabled)
                Spacer()
                Spinner(size: 12)
                CopyButton(help: "Copy the code") { code.userCode }
                Button("Open GitHub") { LinkPolicy.openWeb(code.verificationURI) }.buttonStyle(.secondary)
                Button("Cancel") { github.cancelSignIn() }.buttonStyle(.secondary)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 12)
        }
    }

    private var repositories: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Text("Repositories").font(TextStyle.label).foregroundStyle(Ink.tertiary).padding(.leading, 12)
                Spacer()
                TextField("Filter", text: $github.filter, prompt: Text("Filter by owner or name")).textFieldStyle(.roundedBorder).frame(width: 220)
            }
            SettingsGroup {
                if github.repos.isEmpty {
                    SettingsLine(title: "No repositories yet", detail: "Repositories your GitHub account can read show here.") { EmptyView() }
                }
                ForEach(github.shownRepos) { repo in
                    SettingsLine(title: repo.fullName, detail: [repo.private ? "Private" : nil, repo.archived ? "Archived" : nil, repo.key.map { "Added as \($0)" }]
                        .compactMap { $0 }.joined(separator: " · ")) {
                        Toggle(repo.fullName, isOn: binding(for: repo)).labelsHidden().toggleStyle(.checkbox).disabled(repo.key != nil)
                    }
                }
            }
            HStack {
                Spacer()
                ActionButton(github.picked.isEmpty ? "Add Repositories" : "Add \(plural(github.picked.count, "Repository", "Repositories"))") {
                    await github.addPicked(model.client)
                }
                .buttonStyle(.secondary)
                .off(github.picked.isEmpty ? "Tick the repositories to add" : nil)
            }
        }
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
