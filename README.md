# Kaysan Launcher

A Windows launcher for two private servers:

- **Azurepro** — [gitlab.com/na-group9403544/azurepro](https://gitlab.com/na-group9403544/azurepro) (`main`)
- **kaysanrooms** — [gitlab.com/na-group9403544/kaysanrooms](https://gitlab.com/na-group9403544/kaysanrooms) (`main`, or **Audio** = `kaysanroomswithparse`)

It downloads each server, pulls updates from GitLab, rebuilds when something changed and starts the game, using each repository's own build and play scripts. The interface uses a liquid glass design.

## For players

1. Download `Kaysan Launcher_x.y.z_x64-setup.exe` from [Releases](../../releases/latest) and run it.
2. Open **Setup** and install anything missing (Git, Zig 0.16.0, Python, Node.js).
3. Pick a game, press **Install**, then choose your game folder and press **Play**.

The launcher updates itself and the servers automatically. Your saves stay in each server's own folder and are never touched by updates or repairs.

## Development

Requires Node.js 22+, Rust (stable, MSVC) and the Visual Studio C++ build tools.

```powershell
npm install
npm run tauri dev      # run the app
npm run dev            # UI only, in a browser, with preview data
npm run tauri build    # installer in src-tauri/target/release/bundle/nsis
```

| Path | What |
| --- | --- |
| `src-tauri/src/games.rs` | The two servers: repos, branches, scripts, client checks |
| `src-tauri/src/lib.rs` | Install / update / build / launch tasks and Tauri commands |
| `src-tauri/src/prereqs.rs` | Tool checks and one-click installs |
| `src/routes/+page.svelte` | The interface |
| `src/lib/glass.ts`, `liquid-glass.css` | Liquid glass (from stormaref/LiquidGlassSkill, MIT) |
| `src/lib/updater.ts` | Launcher self-update |

## Releasing

1. Bump `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`.
2. Commit, then tag and push: `git tag v0.2.0 && git push origin v0.2.0`.
3. GitHub Actions builds and signs the installer and publishes the release with `latest.json`. Installed launchers pick it up within an hour, or on next start.

Signing uses the `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`) repository secrets. Keep a backup of the private key: without it, existing installs can't verify new updates.

## License

MIT for the launcher. The liquid glass refraction is ported from liquid-glass-js (MIT, © 2025 Armagan Amcalar) via stormaref/LiquidGlassSkill (MIT).
