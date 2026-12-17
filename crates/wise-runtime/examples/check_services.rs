//! Prints what Wise's Services page shows: `cargo run -p wise-runtime --example check_services`.
use wise_runtime::connect::{SERVICES, test};

#[tokio::main]
async fn main() {
    let root = std::env::temp_dir().join("wise-check-services");
    for provider in SERVICES {
        println!("{:?}", test(&root, provider, None).await);
    }
}
