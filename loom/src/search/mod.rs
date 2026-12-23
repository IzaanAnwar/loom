//! LOOM-158 search. One index (schema v12 `search_*`) over loom's rows, the owner's prompts, the agents' final answers
//! and reports, and the Markdown docs. "Find the words": FTS5 with query understanding, snippets that say where they
//! matched, and an eval harness. "Find the meaning": embeddings in `search_chunk.emb` (`embed`, kept by the app or `loom serve`),
//! a meaning leg fused with the words, Related and the duplicate check (`related`). `fresh` keeps the index current
//! with no server.

pub mod chat;
pub mod docs;
pub mod embed;
pub mod engine;
pub mod eval;
pub mod fresh;
pub mod index;
pub mod model;
pub mod query;
pub mod related;
pub mod sock;
pub mod sources;
pub mod text;
pub mod transcript;
