#[allow(dead_code)]
pub mod broker_client;
#[allow(dead_code)]
pub mod github_sync;
#[allow(dead_code)]
pub mod http_proto;

fn main() {
    println!("teamd {}", teamd_core::VERSION);
}
