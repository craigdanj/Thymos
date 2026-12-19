//! The standalone app: `cargo run`, or `cargo run -- --help` for its options.

fn main() {
    if let Err(e) = ichos::standalone::run::<kithara::Kithara>() {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
