//! Which function does this call reach? Answers for TypeScript, JavaScript and Python from source alone: no compiler, no
//! language server, no installed packages, and nothing of the project is run.
//!
//! Files are parsed when a question needs them; no answer is stored, so none can outlive the source it came from.

#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used)]
#![deny(clippy::expect_used)]
#![warn(clippy::all)]

mod ambient;
mod annotations;
mod calls;
mod infer;
pub mod ir;
mod lower;
mod members;
pub mod project;
mod python;
pub mod query;
mod resolve;
pub mod systems;
mod typescript;
mod values;
pub mod walk;

pub use infer::{At, Program, Without};
pub use ir::{line_starts, Lang};
pub use project::Source;
pub use query::UsesKind;
pub use resolve::{Link, LinkKind, Place, Status};

/// Is this a file whose names can be resolved?
pub fn supported(path: &str) -> bool {
    [
        ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs", ".py", ".pyi",
    ]
    .iter()
    .any(|end| path.ends_with(end))
}
