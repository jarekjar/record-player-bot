fn main() {
    // Listing the commands makes them need a permission, which only the app's own page has.
    let commands = tauri_build::AppManifest::new().commands(&["call", "frames"]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(commands)).expect("tauri build");
}
