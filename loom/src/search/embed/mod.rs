//! Meaning search's embeddings. bge-small-en-v1.5 (BAAI, MIT, 384 dims) as int8 ONNX, run by the
//! official ONNX Runtime loaded from the models directory (`loom search setup` puts both there, pinned and checked by
//! SHA-256; nothing is downloaded at build or run time). Only the keeper (the app or `loom serve`) loads the model;
//! every other process asks it over `search.sock`, and with no keeper search is words only.

pub mod setup;
pub mod wordpiece;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use wordpiece::WordPiece;

pub const DIMS: usize = 384;
pub const BLOB_LEN: usize = DIMS * 4;
/// Stored in meta `search.model`; a different id re-embeds everything.
pub const MODEL_ID: &str = "bge-small-en-v1.5-int8@ea104dac";
const MAX_TOKENS: usize = 512;
const QUERY_INSTRUCTION: &str = "Represent this sentence for searching relevant passages: ";
/// The model leaves memory after this long unused; the next embed loads it again (about 70 ms).
pub const IDLE_UNLOAD: Duration = Duration::from_secs(600);

/// A file `loom search setup` installs, and what it must hash to.
pub struct Pinned {
    pub name: &'static str,
    pub sha256: &'static str,
    pub url: &'static str,
    /// The archive member to take (the URL is a .tgz), checked by `archive_sha256` first.
    pub member: Option<&'static str>,
    pub archive_sha256: Option<&'static str>,
}

pub const MODEL: Pinned = Pinned {
    name: "bge-small-en-v1.5-int8.onnx",
    sha256: "6c9c6101a956d62dfb5e7190c538226c0c5bb9cb27b651234b6df063ee7dbfe4",
    url: "https://huggingface.co/Xenova/bge-small-en-v1.5/resolve/ea104dacec62c0de699686887e3f920caeb4f3e3/onnx/model_quantized.onnx",
    member: None,
    archive_sha256: None,
};

pub const VOCAB: Pinned = Pinned {
    name: "bge-small-en-v1.5-vocab.txt",
    sha256: "07eced375cec144d27c900241f3e339478dec958f92fddbc551f295c992038a3",
    url: "https://huggingface.co/BAAI/bge-small-en-v1.5/resolve/5c38ec7c405ec4b44b94cc5a9bb96e735b38267a/vocab.txt",
    member: None,
    archive_sha256: None,
};

/// ONNX Runtime 1.31.0's own build for this platform; None where loom pins none (meaning search stays off there).
pub fn runtime() -> Option<Pinned> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(Pinned {
            name: "libonnxruntime.1.31.0.dylib",
            sha256: "2a50a63e7f41f8d4d551d3ee47248df3864f6540109fce8ad520ca3b51af4b70",
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-osx-arm64-1.31.0.tgz",
            member: Some("onnxruntime-osx-arm64-1.31.0/lib/libonnxruntime.1.31.0.dylib"),
            archive_sha256: Some("1031b36dd3bdaa8d976a6130d9cf2a05e9be320b93ae804f8427b91dc3432afc"),
        })
    } else {
        None
    }
}

/// `<data dir>/models`, next to loom.db.
pub fn models_dir(db: &Path) -> PathBuf {
    db.parent().map(|d| d.join("models")).unwrap_or_else(|| PathBuf::from("models"))
}

pub fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Why meaning search is off, or that it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Semantic {
    On,
    /// Loading the model (after a start, a re-exec or an idle unload).
    Loading,
    /// `loom search setup` has not been run.
    NoModel,
    /// No ONNX Runtime is pinned for this platform.
    Unsupported,
    /// No keeper answered: the loom app (or `loom serve`) holds the model, and without one search is words only.
    NoServe,
    Failed,
}

impl Semantic {
    pub fn line(self) -> &'static str {
        match self {
            Semantic::On => "semantic: on",
            Semantic::Loading => "semantic: loading (meaning search starts in a moment)",
            Semantic::NoModel => "semantic: off (no model: run `loom search setup`)",
            Semantic::Unsupported => "semantic: off (no pinned ONNX Runtime for this platform)",
            Semantic::NoServe => "semantic: off (meaning search is on while the loom app is open)",
            Semantic::Failed => "semantic: off (the model failed to load)",
        }
    }
}

/// The installed files, when all are there (their hashes are checked when the model loads).
pub fn installed(dir: &Path) -> std::result::Result<[PathBuf; 3], Semantic> {
    let rt = runtime().ok_or(Semantic::Unsupported)?;
    let files = [dir.join(MODEL.name), dir.join(VOCAB.name), dir.join(rt.name)];
    if files.iter().all(|f| f.is_file()) { Ok(files) } else { Err(Semantic::NoModel) }
}

struct Model {
    session: ort::session::Session,
    tok: WordPiece,
}

static RUNTIME: OnceLock<std::result::Result<ort::environment::Environment, String>> = OnceLock::new();

fn ort_err<E: std::fmt::Display>(e: E) -> Error {
    Error::internal(format!("ONNX Runtime: {e}"))
}

impl Model {
    fn load(dir: &Path) -> Result<Model> {
        let [model, vocab, dylib] = installed(dir).map_err(|s| Error::internal(s.line()))?;
        let rt = runtime().ok_or_else(|| Error::internal(Semantic::Unsupported.line()))?;
        for (path, want) in [(&model, MODEL.sha256), (&vocab, VOCAB.sha256), (&dylib, rt.sha256)] {
            if sha256_file(path)? != want {
                return Err(Error::internal(format!(
                    "{} does not match its pinned SHA-256; run `loom search setup` again",
                    path.display()
                )));
            }
        }
        let env = RUNTIME
            .get_or_init(|| {
                ort::init_from(&dylib)
                    .map_err(|e| e.to_string())?
                    .with_name("loom")
                    .with_telemetry(false)
                    .build()
                    .map_err(|e| e.to_string())
            })
            .as_ref()
            .map_err(|e| Error::internal(format!("ONNX Runtime: {e}")))?;
        let session = ort::session::Session::builder(env)
            .map_err(ort_err)?
            .with_intra_threads(1)
            .map_err(ort_err)?
            .with_inter_threads(1)
            .map_err(ort_err)?
            .with_intra_op_spinning(false)
            .map_err(ort_err)?
            .with_inter_op_spinning(false)
            .map_err(ort_err)?
            .commit_from_file(&model)
            .map_err(ort_err)?;
        let tok = WordPiece::new(&std::fs::read_to_string(&vocab)?)?;
        Ok(Model { session, tok })
    }

    /// The text's CLS vector, L2-normalised.
    fn embed(&mut self, text: &str) -> Result<Vec<f32>> {
        use ort::value::Tensor;
        let ids = self.tok.encode(text, MAX_TOKENS);
        let n = ids.len();
        let tensor = |v: Vec<i64>| Tensor::from_array(([1usize, n], v)).map_err(ort_err);
        let out = self
            .session
            .run(ort::inputs![
                "input_ids" => tensor(ids)?,
                "attention_mask" => tensor(vec![1; n])?,
                "token_type_ids" => tensor(vec![0; n])?,
            ])
            .map_err(ort_err)?;
        let (_, data) = out[0].try_extract_tensor::<f32>().map_err(ort_err)?;
        let mut v = data.get(..DIMS).ok_or_else(|| Error::internal("the model returned too few values"))?.to_vec();
        normalise(&mut v);
        Ok(v)
    }
}

pub fn normalise(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 0.0 {
        v.iter_mut().for_each(|x| *x /= norm);
    }
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

pub fn to_blob(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

pub fn from_blob(b: &[u8]) -> Option<Vec<f32>> {
    (b.len() == BLOB_LEN).then(|| b.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

const ST_IDLE: u8 = 0;
const ST_LOADING: u8 = 1;
const ST_READY: u8 = 2;
const ST_FAILED: u8 = 3;

/// The model in this process, shared by its searches, the socket and the keeper's backfill. Loaded on first
/// use, dropped after `IDLE_UNLOAD`. Queries say they are waiting, and the backfill steps aside for them.
pub struct Embedder {
    dir: PathBuf,
    model: Mutex<Option<(Model, Instant)>>,
    state: AtomicU8,
    waiting: AtomicUsize,
    failure: Mutex<Option<String>>,
}

impl Embedder {
    pub fn new(dir: PathBuf) -> Embedder {
        Embedder {
            dir,
            model: Mutex::new(None),
            state: AtomicU8::new(ST_IDLE),
            waiting: AtomicUsize::new(0),
            failure: Mutex::new(None),
        }
    }

    pub fn status(&self) -> Semantic {
        if let Err(s) = installed(&self.dir) {
            return s;
        }
        match self.state.load(Ordering::Relaxed) {
            ST_LOADING => Semantic::Loading,
            ST_FAILED => Semantic::Failed,
            _ => Semantic::On,
        }
    }

    pub fn failure(&self) -> Option<String> {
        self.failure.lock().ok().and_then(|f| f.clone())
    }

    pub fn available(&self) -> bool {
        matches!(self.status(), Semantic::On | Semantic::Loading)
    }

    fn with_model<T>(&self, f: impl FnOnce(&mut Model) -> Result<T>) -> Result<T> {
        let mut slot = self.model.lock().map_err(|_| Error::internal("the embedder panicked"))?;
        if slot.is_none() {
            if self.state.load(Ordering::Relaxed) == ST_FAILED {
                return Err(Error::internal(self.failure().unwrap_or_else(|| "the model failed to load".into())));
            }
            self.state.store(ST_LOADING, Ordering::Relaxed);
            match Model::load(&self.dir) {
                Ok(m) => {
                    *slot = Some((m, Instant::now()));
                    self.state.store(ST_READY, Ordering::Relaxed);
                }
                Err(e) => {
                    crate::errln!("loom: meaning search: {}", e.message);
                    if let Ok(mut f) = self.failure.lock() {
                        *f = Some(e.message.clone());
                    }
                    self.state.store(ST_FAILED, Ordering::Relaxed);
                    return Err(e);
                }
            }
        }
        let (m, used) = slot.as_mut().expect("loaded above");
        *used = Instant::now();
        f(m)
    }

    /// A query's vector (bge's query instruction in front); queries go before the backfill.
    pub fn query(&self, q: &str) -> Result<Vec<f32>> {
        self.waiting.fetch_add(1, Ordering::SeqCst);
        let out = self.with_model(|m| m.embed(&format!("{QUERY_INSTRUCTION}{q}")));
        self.waiting.fetch_sub(1, Ordering::SeqCst);
        out
    }

    /// A passage's vector: an indexed chunk with its context header, or a new item's text.
    pub fn passage(&self, text: &str) -> Result<Vec<f32>> {
        self.with_model(|m| m.embed(text))
    }

    pub fn queries_waiting(&self) -> bool {
        self.waiting.load(Ordering::SeqCst) > 0
    }

    /// Frees the model's memory once it has been idle for `idle`.
    pub fn unload_if_idle(&self, idle: Duration) {
        if let Ok(mut slot) = self.model.try_lock()
            && slot.as_ref().is_some_and(|(_, used)| used.elapsed() >= idle)
        {
            *slot = None;
            self.state.store(ST_IDLE, Ordering::Relaxed);
        }
    }

    /// Forgets a load failure so the next embed tries again (after `loom search setup` fixed the files).
    pub fn retry(&self) {
        let _ = self.state.compare_exchange(ST_FAILED, ST_IDLE, Ordering::Relaxed, Ordering::Relaxed);
    }
}

/// What the backfill embeds with: the model, or a stand-in in tests.
pub trait Passages {
    fn passage(&self, text: &str) -> Result<Vec<f32>>;
    fn queries_waiting(&self) -> bool {
        false
    }
}

impl Passages for Embedder {
    fn passage(&self, text: &str) -> Result<Vec<f32>> {
        Embedder::passage(self, text)
    }
    fn queries_waiting(&self) -> bool {
        Embedder::queries_waiting(self)
    }
}

/// Lowers the calling thread's priority (macOS: the utility QoS class; elsewhere nice 10), so the backfill stays
/// behind everything the owner is doing.
pub fn background_thread() {
    #[cfg(target_os = "macos")]
    unsafe {
        libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
    }
    #[cfg(target_os = "linux")]
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
    }
}

/// Sleeps `d` on time. macOS stretches a low-priority thread's sleeps (12 ms to about 100 ms at utility), so for
/// the sleep the thread takes the default class, then its own again; an idle thread costs no CPU either way.
pub fn sleep_on_time(d: std::time::Duration) {
    #[cfg(target_os = "macos")]
    unsafe {
        use libc::qos_class_t::{QOS_CLASS_BACKGROUND, QOS_CLASS_DEFAULT, QOS_CLASS_UNSPECIFIED, QOS_CLASS_UTILITY};
        let (mut class, mut relative) = (QOS_CLASS_UNSPECIFIED, 0);
        libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut relative);
        let low = matches!(class, QOS_CLASS_UTILITY | QOS_CLASS_BACKGROUND);
        if low {
            libc::pthread_set_qos_class_self_np(QOS_CLASS_DEFAULT, 0);
        }
        std::thread::sleep(d);
        if low {
            libc::pthread_set_qos_class_self_np(class, relative);
        }
    }
    #[cfg(not(target_os = "macos"))]
    std::thread::sleep(d);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A low-priority thread's gap sleeps take about as long as asked, not the ~100 ms macOS stretches them to.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_background_thread_sleeps_on_time() {
        let took = std::thread::spawn(|| {
            background_thread();
            let start = std::time::Instant::now();
            for _ in 0..10 {
                sleep_on_time(std::time::Duration::from_millis(12));
            }
            start.elapsed()
        })
        .join()
        .unwrap();
        assert!(took < std::time::Duration::from_millis(400), "10 sleeps of 12 ms took {took:?}");
    }

    #[test]
    fn blobs_round_trip_and_reject_other_lengths() {
        let mut v: Vec<f32> = (0..DIMS).map(|i| i as f32 - 100.0).collect();
        normalise(&mut v);
        assert!((dot(&v, &v) - 1.0).abs() < 1e-5);
        assert_eq!(from_blob(&to_blob(&v)).unwrap(), v);
        assert!(from_blob(&[]).is_none(), "an empty blob marks a chunk too short to embed");
    }

    #[test]
    fn without_the_files_meaning_search_says_how_to_turn_it_on() {
        let dir = std::env::temp_dir().join(format!("loom-models-none-{}", std::process::id()));
        let e = Embedder::new(dir);
        let s = e.status();
        assert!(matches!(s, Semantic::NoModel | Semantic::Unsupported), "{s:?}");
        assert!(!e.available());
        assert!(e.query("tld scope").is_err());
    }
}
