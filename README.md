# Kaysan Launcher

![Kaysan Launcher on the Azurepro tab, with Lan Xiangzi as the background](docs/screenshot.webp)

A Windows and Linux launcher for two private servers:

- **Azurepro** — [gitlab.com/na-group9403544/azurepro](https://gitlab.com/na-group9403544/azurepro) (`main`)
- **kaysanrooms** — [gitlab.com/j4rv/kaysanrooms](https://gitlab.com/j4rv/kaysanrooms) (`main`, or **Audio** = `kaysanroomswithparse`)

It downloads each server, pulls updates from GitLab, rebuilds when something changed and starts the game, using each repository's own build and play scripts. The interface uses a liquid glass design.

## For players

1. On Windows, download `KaysanLauncher.exe` from [Releases](../../releases/latest). On Linux, build a native package using the Development instructions below.
2. Open **Setup** and install the required tools. Linux users install them with their distribution's package manager; the launcher checks for Git, Zig 0.16.0, Python 3.9+, Node.js 22+, Wine and aria2.
3. Pick a game, press **Install**, then choose your game folder and press **Play**.

On Linux, choose the Windows game folder inside a 64-bit Wine/Lutris prefix (under `drive_c`). The launcher derives and exports that prefix as `WINEPREFIX` when running server scripts. Windows executables run with `wine` by default; set `KAYSAN_WINE` to a Wine-compatible executable to use another runner, such as Lutris's GE-Proton `bin/wine`: `KAYSAN_WINE="/absolute/path/to/GE-Proton/bin/wine" kaysanlauncher`. The override is an executable path, not Steam Proton's `proton` launcher command. kaysanrooms uses POSIX `.sh` entry points from its checkout; Azurepro currently uses PowerShell 7.

Linux builds do not self-update; install a newer package or build manually. Windows-only features—self-updating EXEs, NTFS combat-log compression and in-process DLL injection—are not available on Linux; configure Wine DLL overrides in Lutris instead.

On Windows the launcher updates itself; on both platforms it can update the servers automatically. Your saves stay in each server's own folder and are never touched by updates or repairs.

## Companion apps

- **[AzureCTL](https://github.com/kaysanna/azurectl/releases/latest)** — admin controls for the Azurepro server: characters, gear, Anima, Kibo and World Difficulty.
- **[LiveMeter](https://github.com/kaysanna/livemeter/releases/latest)** — live damage meter and combat reports for kaysanrooms.

Both are single EXEs that update themselves, and both are linked in the launcher under **Settings → Companion apps**.

## Development

Requires Node.js 22+ and Rust stable. Windows builds also need the Visual Studio C++ build tools. Linux builds need the Tauri system libraries (including WebKitGTK 4.1 and GTK 3 development headers), plus Wine, Git, Zig 0.16.0, Python 3.9+, Node.js 22+ and aria2. Azurepro still requires PowerShell 7 on Linux; kaysanrooms does not.

```powershell
npm install
npm run tauri dev      # run the app
npm run dev            # UI only, in a browser, with preview data
npm run tauri build -- --no-bundle   # src-tauri/target/release/kaysanlauncher.exe
```

On Linux, install Tauri's prerequisites for your distribution (for Debian/Ubuntu: `build-essential curl wget file libssl-dev libgtk-3-dev libwebkit2gtk-4.1-dev libxdo-dev librsvg2-dev`) and build native packages with:

```sh
npm install
npm run tauri dev
npm run tauri build -- --bundles deb,appimage
```

The launcher binary is under `src-tauri/target/release/`; bundles are in `src-tauri/target/release/bundle/`. kaysanrooms runs its Linux `.sh` scripts natively. Azurepro's PowerShell scripts are run by `pwsh` until they are ported.

| Path | What |
| --- | --- |
| `src-tauri/src/games.rs` | The two servers: repos, branches, scripts, client checks |
| `src-tauri/src/lib.rs` | Install / update / build / launch tasks and Tauri commands |
| `src-tauri/src/prereqs.rs` | Tool checks and one-click installs |
| `src-tauri/src/slim.rs` | The slim game client (beta) |
| `src/routes/+page.svelte` | The interface |
| `src/lib/glass.ts`, `liquid-glass.css` | Liquid glass (from stormaref/LiquidGlassSkill, MIT) |
| `src-tauri/src/selfupdate.rs` | Launcher self-update |
| `src-tauri/src/logs.rs` | Optional combat log compression when the launcher closes |

## Releasing

Windows releases are built on your PC, the same way as AzureCTL:

1. Bump `version` in `src-tauri/tauri.conf.json`, `src-tauri/Cargo.toml` and `package.json`.
2. Commit and push to `main`.
3. Run `powershell -ExecutionPolicy Bypass -File scripts\publish-release.ps1`.

The script builds the EXE, uploads it as the only asset of a new release, checks that GitHub's SHA-256 digest matches the file, and publishes it. Older releases stay up.

## Windows self-update

Once per launch the app asks GitHub's latest-release API for a newer version. If there is one, it downloads `KaysanLauncher.exe` in the background and checks its size and SHA-256 against the digest GitHub reports. When you close the launcher, or click **Restart now**, a staged copy replaces the EXE (Restart now also opens the new version). Server files, saves and settings are never touched.

## Game client updates

[`clients.json`](clients.json) lists, per game, the client version the server needs, the full client download and Zift patches (`.ziff`) between versions. The launcher reads it from this repo on start and on every update check, so adding a patch link only needs a commit to `main`, not a new release.

The launcher reads the client version from the game folder (`version_info` for kaysanrooms) and compares it with `current`. If a chain of patches leads there, **Update game** downloads each `.ziff` (resumable), clears read-only flags in the game folder, applies it with Zift and checks the new version. The full client can be downloaded and extracted from the Game client menu instead.

To let players download a version before the server moves to it, add its patch entry and set `preload` to that version. The launcher (0.1.21+) offers the download, keeps the client on `current`, and applies the downloaded patch once `current` changes.

To add a version: add a patch entry (`from`, `to`, `url`, `size` in bytes, optional `sha256`), set `current`, and update `full` if there's a new full client. A full client packed as `.tar.zst` goes under `fullZst` instead, with the same fields (remove `full`): launchers before 0.1.20 can only extract zips, and they ignore that key.

## Slim game client (beta)

Off by default, under **Settings → Slim game client**, and only for kaysanrooms' Main branch. A slim client takes about 9 GiB instead of 75: it keeps what the production game lacks and reads the rest from the player's production install while the game runs. The switch stays disabled until a production game folder is chosen, and turning it on changes nothing on disk. **Slim my install** then makes a slim copy next to the current client, after a confirmation. The full client stays until the player deletes it with a separate button.

The format belongs to the server: `slim.rs` runs `scripts\direct_client.py` from the checkout to make, update and repair slim folders, and Play runs the same tool first so a production update is picked up. A first install starts from the version in the checkout's `scripts\direct-release.json`; while that has no links, the launcher says the slim client isn't available yet. From there on a slim client uses the same `.ziff` patches from `clients.json` as a full one, including preloading, so a new version needs nothing extra. The tool reads the patch itself; Zift never runs on a slim folder.

## License

MIT for the launcher. The liquid glass refraction is ported from liquid-glass-js (MIT, © 2025 Armagan Amcalar) via stormaref/LiquidGlassSkill (MIT).

The launcher ships an unmodified copy of [Zift](https://git.dynamibyte.com/DynamiByte/Zift) (AGPL-3.0) to apply game client patches, and an unmodified copy of [aria2](https://github.com/aria2/aria2) 1.37.0 (GPL-2.0, license in `src-tauri/assets/aria2/COPYING`) to download them; their source is available from those repositories.
