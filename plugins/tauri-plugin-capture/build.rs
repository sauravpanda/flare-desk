fn main() {
    // No commands for the page: only the host may call this plugin, and it
    // checks what comes back before the page sees it.
    tauri_plugin::Builder::new(&[]).ios_path("ios").build();
}
