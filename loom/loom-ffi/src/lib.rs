use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, mpsc};
use std::thread::{self, JoinHandle};

use loom::error::{Error, Result};
use serde_json::{Value, json};

mod c_abi;
mod c_abi_launch;
mod pages;
mod runtime;
mod steer;
mod town;
mod views;

use runtime::{Paths, Runtime};

uniffi::setup_scaffolding!();

struct Call {
    name: String,
    args: String,
    reply: mpsc::Sender<Result<Value>>,
}

#[derive(uniffi::Object)]
pub struct DesktopCore {
    sender: Option<mpsc::Sender<Call>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

#[derive(Debug, uniffi::Error)]
pub enum OpenError {
    Database { message: String },
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database { message } => f.write_str(message),
        }
    }
}

impl std::error::Error for OpenError {}

#[uniffi::export]
impl DesktopCore {
    #[uniffi::constructor]
    pub fn open(options: String) -> std::result::Result<Self, OpenError> {
        Self::start(&options).map_err(|error| OpenError::Database { message: error.message })
    }

    pub fn call(&self, name: String, args: String) -> String {
        json_answer(self.send(name, args))
    }

    pub fn changes_poll(&self, after_seq: i64, limit: u32) -> String {
        self.call("changes.poll".into(), json!({ "after_seq": after_seq, "limit": limit }).to_string())
    }
}

/// The paths the app opens: its `--config` and `--db` launch arguments when given, else the user's loom setup.
#[uniffi::export]
pub fn desktop_paths(config: Option<String>, database: Option<String>) -> String {
    json_answer(Paths::launch(config, database).and_then(runtime::value))
}

impl DesktopCore {
    fn start(options: &str) -> Result<Self> {
        let paths = runtime::decode(options)?;
        let (sender, calls) = mpsc::channel::<Call>();
        let (ready, initialized) = mpsc::channel();
        let worker = thread::Builder::new().name("loom-desktop".into()).spawn(move || {
            let mut runtime = match Runtime::open(paths) {
                Ok(runtime) => {
                    let _ = ready.send(Ok(()));
                    runtime
                }
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                }
            };
            for call in calls {
                let result = guarded(|| runtime.dispatch(&call.name, &call.args));
                let _ = call.reply.send(result);
            }
        })?;
        initialized.recv().map_err(|_| Error::internal("the desktop database worker did not start"))??;
        Ok(Self { sender: Some(sender), worker: Mutex::new(Some(worker)) })
    }

    fn send(&self, name: String, args: String) -> Result<Value> {
        let (reply, response) = mpsc::channel();
        self.sender
            .as_ref()
            .ok_or_else(worker_stopped)?
            .send(Call { name, args, reply })
            .map_err(|_| worker_stopped())?;
        response.recv().map_err(|_| worker_stopped())?
    }
}

impl Drop for DesktopCore {
    fn drop(&mut self) {
        self.sender.take();
        if let Ok(worker) = self.worker.get_mut()
            && let Some(worker) = worker.take()
        {
            let _ = worker.join();
        }
    }
}

fn worker_stopped() -> Error {
    Error::internal("the desktop database worker stopped")
}

fn guarded<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| Err(Error::internal("the desktop operation panicked")))
}

fn json_answer(result: Result<Value>) -> String {
    match result {
        Ok(value) => json!({ "ok": value }).to_string(),
        Err(error) => json!({ "error": error }).to_string(),
    }
}
