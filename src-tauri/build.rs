fn main() {
    #[cfg(windows)]
    {
        // Embed app.manifest so Windows always starts the launcher as administrator.
        let windows =
            tauri_build::WindowsAttributes::new().app_manifest(include_str!("app.manifest"));
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("failed to run the Tauri build script");
    }
    #[cfg(not(windows))]
    tauri_build::try_build(tauri_build::Attributes::new())
        .expect("failed to run the Tauri build script");
}
