#[cfg(windows)]
fn main() {
    // Named one letter away from the product binary, and it runs the same
    // engine — so the only symptom of launching the wrong one is "the gestures
    // work but there's no UI". Say so up front.
    eprintln!("=== handwrite: DEV CONSOLE RUNNER (engine only) ===");
    eprintln!("No window, no tray, no overlay. For the product, run trackpad-handwriting.exe.");
    handwriting::runtime::run_console();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("handwrite is Windows-only");
}
