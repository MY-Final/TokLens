//! Antigravity conversation SQLite: protobuf metadata only, never prompts.
mod discovery;
mod parser;
mod protobuf;
mod sync;

pub use sync::AntigravityCollector;
const PARSER_VERSION: i64 = 1;

#[cfg(test)]
mod tests;
