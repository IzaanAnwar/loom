import SwiftUI

/// Under each of the owner's GitHub logins, the organisations it belongs to, each with a switch: on, full throttle
/// covers its repos; off, it never does (`self.github_skip_orgs`). Each change asks for Touch ID.
struct ThrottleOrgs: View {
    let data: SettingsData
    let memberships: [ThrottleLogin]
    /// The stored skip list, so an organisation of a login no longer listed stays off.
    let skipped: [String]

    var body: some View {
        ForEach(memberships) { login in
            VStack(alignment: .leading, spacing: 0) {
                SettingsLine(title: "Organisations of \(login.login)", detail: Self.detail(login)) { EmptyView() }
                ForEach(login.orgs) { org in
                    SettingsLine(title: org.name, detail: org.on ? "Covered" : "Never covered") {
                        Toggle(org.name, isOn: Binding(get: { org.on }, set: { turn(org.name, on: $0) }))
                            .labelsHidden()
                            .toggleStyle(.switch)
                            .controlSize(.small)
                            .accessibilityLabel("Full throttle covers \(org.name)")
                    }
                    .padding(.leading, 20)
                }
            }
        }
    }

    static func detail(_ login: ThrottleLogin) -> String {
        if let error = login.error { return "GitHub couldn’t be read: \(error)" }
        if login.unchecked { return "loom asks GitHub when you open Settings or turn full throttle on." }
        if login.orgs.isEmpty { return "It belongs to no organisation." }
        return "Full throttle covers repos of the ones switched on. A change applies when you turn it on again; switching one off applies at once."
    }

    /// The skip list with `name` taken out (on) or added (off).
    static func skipList(_ skipped: [String], _ name: String, on: Bool) -> [String] {
        let rest = skipped.filter { $0.caseInsensitiveCompare(name) != .orderedSame }
        return on ? rest : rest + [name]
    }

    private func turn(_ name: String, on: Bool) {
        let value = SettingList.joined(Self.skipList(skipped, name, on: on))
        let done = on ? "\(name) is covered again" : "\(name) is never covered"
        Task { await data.settings.act(data.model, .settingsSet, ["key": "self.github_skip_orgs", "value": .string(value)], done: done) }
    }
}
