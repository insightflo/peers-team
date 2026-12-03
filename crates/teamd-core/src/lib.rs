pub mod db;
pub mod seed;

#[cfg(test)]
mod tests;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub use db::DbError;
pub use seed::seed_demo_data;
