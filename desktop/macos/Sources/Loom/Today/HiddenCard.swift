import AppKit
import SwiftUI

/// Why this window shows no decisions, in the Needs-you slot where they would be: the session that opened it and
/// why the rule exists, or the config that hides them.
struct HiddenCard: View {
    let hidden: JSON
    @State private var explaining = false

    var body: some View {
        switch hidden["reason"].string {
        case "agent_session": agentCard
        default: configCard
        }
    }

    private var session: String { hidden["session"].string ?? "An agent session" }

    private var agentCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Image(systemName: "lock.fill")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(Ink.ask)
                .frame(width: 36, height: 36)
                .background(Circle().fill(Ink.askFill))
                .accessibilityHidden(true)
            Text("Your decisions are hidden in this window").displayStyle().foregroundStyle(Ink.label)
            Text("\(session), one of your agent sessions, opened this copy of Loom. Loom never shows or answers your decisions in a window an agent opened, so no agent can approve its own work.")
                .font(TextStyle.body).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            Text("To see them, quit this window and open Loom from the Dock or Spotlight.")
                .font(TextStyle.body).foregroundStyle(Ink.label).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Button("Quit This Window") { NSApp.terminate(nil) }.buttonStyle(.secondary)
                Button("Why This Rule") { explaining = true }
                    .buttonStyle(.quietLink)
                    .popover(isPresented: $explaining, arrowEdge: .bottom) {
                        Text("An agent that could see your decisions could also answer them, and approve its own merge. Loom tells the windows apart by who started them: a window an agent session started reads the board, the room and insights, but never your asks.")
                            .font(TextStyle.body)
                            .frame(width: 300)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(14)
                    }
            }
            Rectangle().fill(Ink.line).frame(height: 1)
            Text("Boards, the room and insights work here as usual.").font(TextStyle.callout).foregroundStyle(Ink.tertiary)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surface(Radius.group)
        .accessibilityElement(children: .contain)
    }

    private var command: String { "loom config set self.id <your id>" }

    private var configCard: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: "person.crop.circle.badge.questionmark")
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(Ink.ask)
                .frame(width: 28, height: 28)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text("Decisions show only to this Mac’s owner").font(TextStyle.headline).foregroundStyle(Ink.label)
                Group {
                    if hidden["reason"].string == "not_owner" {
                        Text("Loom here belongs to \(hidden["me"].text), and this window runs as \(hidden["you"].text). Open Loom as \(hidden["me"].text) to answer their decisions.")
                    } else {
                        Text("Loom on this Mac has no owner set, so it can’t tell your decisions apart. In a terminal, run \(Text(command).font(TextStyle.mono)), then reopen Loom.")
                    }
                }
                .font(TextStyle.callout).foregroundStyle(Ink.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 4)
            if hidden["reason"].string != "not_owner" {
                CopyButton(help: "Copy the command") { command }
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .surface(Radius.group)
    }
}
