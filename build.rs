fn main() {
    // Only the Windows overlay needs Tauri's build step (icons, manifest,
    // embedded UI). Checked at runtime because build scripts run on the host.
    if std::env::var("CARGO_CFG_WINDOWS").is_ok() {
        tauri_build::build();
    }
}
