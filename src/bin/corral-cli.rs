//! `corral-cli`: command-line interface for inspecting, organizing, and auto-sorting Corral fences.

fn main() {
    std::process::exit(corral::cli::run_cli());
}
