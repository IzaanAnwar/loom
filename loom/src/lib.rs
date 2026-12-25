// `test-fault` lets a config file replace the agent list, and an agent can write that file: test builds only.
#[cfg(all(feature = "test-fault", not(debug_assertions)))]
compile_error!("the test-fault feature is for test builds; a release build must not carry it");

/// `println!`, with each moved item named by its label (`domain::item_key::shown`): every line loom prints goes
/// through here.
#[macro_export]
macro_rules! outln {
    () => { println!() };
    ($($arg:tt)*) => { println!("{}", $crate::domain::item_key::shown(&format!($($arg)*))) };
}

/// `eprintln!`, with each moved item named by its label (`domain::item_key::shown`): warnings, hints and errors too.
#[macro_export]
macro_rules! errln {
    () => { eprintln!() };
    ($($arg:tt)*) => { eprintln!("{}", $crate::domain::item_key::shown(&format!($($arg)*))) };
}

pub mod cli;
pub mod clock;
pub mod config;
pub mod contract;
pub mod doc;
pub mod domain;
pub mod error;
pub mod gh;
pub mod host;
pub mod hub;
pub mod jira;
pub mod kpi;
pub mod link;
pub mod owner;
pub mod replay;
pub mod search;
pub mod server;
pub mod sessions;
pub mod skills;
pub mod steer;
pub mod store;
pub mod sys;
pub mod system_store;
pub mod model_call;
pub mod terminal;
pub mod vault;
