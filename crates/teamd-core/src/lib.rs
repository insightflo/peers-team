pub mod completion;
pub mod db;
pub mod evidence;
pub mod inflight;
pub mod seed;
pub mod state_machine;
pub mod todo_scan;

#[cfg(test)]
mod tests;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use db::DbError;
pub use seed::seed_demo_data;
