import Foundation

/// A room message, read once from loom's answer: who wrote it, to whom, about what, and what it says in plain words.
struct RoomPost: Identifiable, Hashable {
    let id: String
    let at: Date?
    /// "fyi", "request", "handoff" or "ack".
    let kind: String
    /// The text as written, for copying.
    let text: String
    /// The text as the room shows it.
    let message: PlainWords.Message
    let fromActor: String
    let fromName: String?
    let fromSession: String?
    let who: String?
    /// Written by the owner on this Mac.
    let isMine: Bool
    let to: String?
    let work: String?
    let replies: Int
    let waitsForReply: Bool
    let forOwner: Bool
    let readAt: Date?
    let recipients: Int

    init(_ json: JSON) {
        id = json["id"].text
        at = json["at"].date
        kind = json["kind"].string ?? "fyi"
        text = json["text"].text
        message = PlainWords.Message(text)
        fromActor = json["from_actor"].text
        fromName = json["from_name"].string
        fromSession = json["from_session"].string
        who = json["who"].string
        isMine = json["via"].string == "board"
        to = json["to"].string
        work = json["work"].string
        replies = json["replies"].int ?? 0
        waitsForReply = kind == "request" && json["open"].bool
        forOwner = json["for_owner"].bool
        readAt = json["acked_at"].date
        recipients = json["recipients"].count
    }

    /// A comment on a shared item, which reads as a message.
    init(comment: SharedCard.Comment, me: String) {
        id = comment.id
        at = comment.at.loomDate
        kind = "fyi"
        text = comment.body
        message = PlainWords.Message(comment.body)
        fromActor = comment.author
        fromName = nil
        fromSession = nil
        who = nil
        isMine = comment.author == me
        to = nil
        work = nil
        replies = 0
        waitsForReply = false
        forOwner = false
        readAt = nil
        recipients = 0
    }

    /// Whose run of messages it belongs to.
    var speaker: String { isMine ? "\u{0}me" : who ?? fromName ?? fromActor }

    /// A note loom wrote itself, not a person or a session.
    var isNote: Bool { fromActor.hasPrefix("service:") && kind != "request" }
}

/// What a conversation lists: a message, or loom's notes that came one after another, folded.
enum RoomEntry: Identifiable, Hashable {
    case post(RoomPost)
    case notes([RoomPost])

    var id: String {
        switch self {
        case .post(let post): post.id
        case .notes(let notes): "notes-" + (notes.first?.id ?? "")
        }
    }

    var at: Date? {
        switch self {
        case .post(let post): post.at
        case .notes(let notes): notes.last?.at
        }
    }

    var speaker: String {
        switch self {
        case .post(let post): post.speaker
        case .notes: "\u{0}loom"
        }
    }

    /// Messages with each run of two or more loom notes in a row folded into one entry.
    static func entries(_ posts: [RoomPost]) -> [RoomEntry] {
        var out: [RoomEntry] = []
        var run: [RoomPost] = []
        func close() {
            if run.count > 1 { out.append(.notes(run)) } else { out += run.map(RoomEntry.post) }
            run = []
        }
        for post in posts {
            if post.isNote { run.append(post) } else { close(); out.append(.post(post)) }
        }
        close()
        return out
    }
}

/// One entry as a conversation shows it: under a new day's line or not, and whether it carries on its speaker's run.
/// Made once per answer, never per redraw.
struct MessageLine: Identifiable, Hashable {
    let entry: RoomEntry
    let isFirst: Bool
    let newDay: Date?
    let continues: Bool

    var id: String { entry.id }

    /// A message that follows one from the same speaker within a few minutes, on the same day, leaves out its name
    /// and picture.
    static func lines(_ entries: [RoomEntry]) -> [MessageLine] {
        var out: [MessageLine] = []
        var last: (at: Date?, day: Date?, speaker: String)?
        for entry in entries {
            let at = entry.at
            let day = at.map(Calendar.current.startOfDay)
            var continues = false
            if let last, let at, let then = last.at, case .post(let post) = entry {
                continues = last.speaker == entry.speaker && at.timeIntervalSince(then) < 8 * 60 && last.day == day && post.kind != "handoff"
            }
            out.append(MessageLine(entry: entry, isFirst: last == nil, newDay: day != nil && day != last?.day ? day : nil, continues: continues))
            last = (at, day, entry.speaker)
        }
        return out
    }

    static func lines(_ posts: [RoomPost]) -> [MessageLine] { lines(RoomEntry.entries(posts)) }
}

/// A room channel: everyone, the owner's, a repo's, or an item's thread.
struct RoomChannel: Identifiable, Hashable {
    let id: String
    let kind: String
    let label: String
    let unread: Int
    let lastAt: String

    init(_ json: JSON) {
        id = json["id"].text
        kind = json["kind"].string ?? ""
        label = json["label"].text
        unread = json["unread"].int ?? 0
        described = json["described"].string
        lastAt = json["last_at"].string ?? ""
    }

    /// Everyone, to you, a repo: not an item's thread.
    var isShared: Bool { ["all", "owner", "repo"].contains(kind) }

    /// The channel as people call it.
    var name: String {
        switch kind {
        case "all": "Everyone"
        case "owner": "To you"
        default: label
        }
    }
}

/// One of this Mac's sessions, or a teammate's, as the room lists it.
struct RoomMember: Hashable {
    let sessionId: String
    let handle: String
    /// The room's word: "busy" or "idle" (between turns), "live", "quiet" past `runs.lost_after`, or a run state.
    let status: String
    /// The items it worked on, the latest last.
    let work: [String]
    /// A teammate's session's address, "person/handle".
    let address: String
    let unread: Int
    /// What it is working on, in a line: its description.
    let described: String?
    let lastSeen: JSON
    let started: Date?

    init(_ json: JSON) {
        sessionId = json["session_id"].text
        handle = json["handle"].text
        status = json["status"].string ?? "quiet"
        work = json["work"].array.compactMap(\.string)
        address = json["address"].text
        unread = json["unread"].int ?? 0
        described = json["described"].string
        lastSeen = json["last_seen_at"]
        started = json["since"].date
    }

    /// Its name, or the day it started when it was never named.
    var name: String { PlainWords.session(handle, started: started) }

    /// The name its mark is drawn for: the session it helps, or one shared mark for every session never named, so
    /// they don't each take a colour of their own.
    var markName: String { name == handle ? SpeakerMark.family(handle) : "Session" }
}
