//! Temporary re-export shim while the CLI migrates onto `litert-core`
//! directly. Deleted in the next task.
pub mod api {
    pub use litert_core::openai::*;
}
pub mod config {
    pub use litert_core::config::*;
}
pub mod domain {
    // cli.rs imports `crate::domain::model::{...}`, so the submodule path
    // must survive the shim even though core re-exports it flat.
    pub mod model {
        pub use litert_core::domain::model::*;
    }
}
pub mod logs {
    pub use litert_core::logs::*;
}
pub mod platform {
    pub use litert_core::platform::*;
}
pub mod server {
    pub use litert_core::supervisor::*;
}

pub mod cli;
pub mod repl;

pub use cli::{Ctx, run, run_with};
