use serde::Serialize;

/// What a doc is; it decides the row's group and what a click opens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Item,
    Handoff,
    Comment,
    Evidence,
    Decision,
    Mistake,
    Pr,
    Commit,
    Message,
    Session,
    Prompt,
    Answer,
    Report,
    Doc,
}

pub const KINDS: [Kind; 14] = [
    Kind::Item,
    Kind::Handoff,
    Kind::Comment,
    Kind::Evidence,
    Kind::Decision,
    Kind::Mistake,
    Kind::Pr,
    Kind::Commit,
    Kind::Message,
    Kind::Session,
    Kind::Prompt,
    Kind::Answer,
    Kind::Report,
    Kind::Doc,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    Items,
    Sessions,
    Prs,
    Messages,
    Docs,
}

impl Group {
    pub fn label(self) -> &'static str {
        match self {
            Group::Items => "Items",
            Group::Sessions => "Sessions",
            Group::Prs => "PRs and commits",
            Group::Messages => "Messages",
            Group::Docs => "Docs",
        }
    }
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Item => "item",
            Kind::Handoff => "handoff",
            Kind::Comment => "comment",
            Kind::Evidence => "evidence",
            Kind::Decision => "decision",
            Kind::Mistake => "mistake",
            Kind::Pr => "pr",
            Kind::Commit => "commit",
            Kind::Message => "message",
            Kind::Session => "session",
            Kind::Prompt => "prompt",
            Kind::Answer => "answer",
            Kind::Report => "report",
            Kind::Doc => "doc",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        KINDS.into_iter().find(|k| k.as_str() == s)
    }

    pub fn group(self) -> Group {
        match self {
            Kind::Item | Kind::Handoff | Kind::Comment | Kind::Evidence | Kind::Decision => Group::Items,
            Kind::Mistake | Kind::Session | Kind::Prompt | Kind::Answer | Kind::Report => Group::Sessions,
            Kind::Pr | Kind::Commit => Group::Prs,
            Kind::Message => Group::Messages,
            Kind::Doc => Group::Docs,
        }
    }

    /// Opened in the preview drawer rather than a page of the board.
    pub fn previewed(self) -> bool {
        matches!(self, Kind::Prompt | Kind::Answer | Kind::Report | Kind::Doc)
    }

    /// An item's handoff, comments and evidence share the item's row.
    pub fn of_item(self) -> bool {
        matches!(self, Kind::Item | Kind::Handoff | Kind::Comment | Kind::Evidence)
    }
}

/// A doc for the index, built by `search::sources`.
#[derive(Clone, Debug, PartialEq)]
pub struct NewDoc {
    pub key: String,
    pub kind: Kind,
    pub target: String,
    pub title: String,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub repo: Option<String>,
    pub actor_id: Option<String>,
    pub at: String,
    pub chunks: Vec<NewChunk>,
    pub refs: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewChunk {
    /// What FTS indexes (masked).
    pub body: String,
    /// Stored in `search_chunk.text`; doc sections are not (read from the file when shown).
    pub keep: bool,
    pub src_line: Option<i64>,
    pub src_from: Option<i64>,
    pub src_len: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct DocRow {
    pub id: i64,
    pub key: String,
    pub kind: String,
    pub target: String,
    pub title: String,
    pub work_id: Option<String>,
    pub session_id: Option<String>,
    pub repo: Option<String>,
    pub actor_id: Option<String>,
    pub at: String,
}

impl DocRow {
    pub fn kind(&self) -> Kind {
        Kind::parse(&self.kind).unwrap_or(Kind::Doc)
    }
}

#[derive(Clone, Debug)]
pub struct ChunkRow {
    pub id: i64,
    pub doc_id: i64,
    pub n: i64,
    pub text: Option<String>,
    pub src_line: Option<i64>,
    pub src_from: Option<i64>,
    pub src_len: Option<i64>,
}

/// A file the indexer reads: how far, and what it looked like then.
#[derive(Clone, Debug, PartialEq)]
pub struct SourceRow {
    pub path: String,
    pub size: i64,
    pub mtime: String,
    pub done_off: i64,
    pub done_line: i64,
}
