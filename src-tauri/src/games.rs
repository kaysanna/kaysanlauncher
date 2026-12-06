//! The two servers this launcher manages, and how each one is built and started.
//!
//! Everything here mirrors the repositories' own scripts: the launcher never
//! re-implements a build, it runs the same PowerShell entry points that
//! `build.cmd` / `play.cmd` call (skipping the `.cmd` wrappers only because they
//! `pause` and would hang a hidden window).

use serde::Serialize;

#[derive(Serialize, Clone, Copy)]
pub struct Branch {
    pub name: &'static str,
    pub label: &'static str,
    pub note: &'static str,
}

pub struct GameDef {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub repo: &'static str,
    pub branches: &'static [Branch],
    /// File that must exist in the user's game client folder.
    pub client_marker: &'static str,
    pub client_hint: &'static str,
    /// Image name of the running game, used to detect that it is open.
    pub process_name: &'static str,
    /// Scripts relative to the checkout root.
    pub build_script: &'static str,
    pub play_script: &'static str,
    pub stop_script: &'static str,
    /// Build output that proves a previous build finished.
    pub build_marker: &'static str,
    /// Build script accepts `-Zig <path>`.
    pub build_takes_zig: bool,
    /// Build script accepts `-ClientPath <path>`.
    pub build_takes_client: bool,
    /// Play script supports `-SwitchRevision` (Azurepro's "set aside official downloads").
    pub play_has_switch_revision: bool,
    /// Folder of background artwork inside the checkout. The art stays in the server
    /// repo (user-supplied, owned by its rights holders); the launcher only displays it.
    pub art_dir: &'static str,
    /// The live save the server reads, relative to the checkout. It exists only after
    /// the game has been launched and logged into once.
    pub save_file: &'static str,
    /// Ports the servers listen on (number, is UDP); cleared before launching.
    pub ports: &'static [(u16, bool)],
    /// The TC standard save shipped with the launcher, swapped in on request.
    pub tc_save: &'static [u8],
    /// SHA-256 (hex) of earlier TC standard saves, so a player still on one gets it
    /// upgraded in place rather than set aside as if it were their own save.
    pub tc_previous: &'static [&'static str],
}

pub const GAMES: &[GameDef] = &[
    GameDef {
        id: "azurepro",
        title: "Azurepro",
        subtitle: "Azur Promilia · official JP client 1.0.2",
        repo: "https://gitlab.com/na-group9403544/azurepro.git",
        branches: &[Branch { name: "main", label: "Main", note: "Stable server and English patch" }],
        client_marker: "GameAssembly.dll",
        client_hint: "The official JP game folder that contains GameAssembly.dll",
        process_name: "AzurPromiliaJP.exe",
        build_script: r"server\scripts\build.ps1",
        play_script: r"server\scripts\play.ps1",
        stop_script: r"server\scripts\stop-servers.ps1",
        // Client-specific (Chiyo) resources are prepared by play.ps1 itself, so the
        // plain server binary is the marker for a finished build.
        build_marker: r"server\zig-out\bin\zetsa-gamesv-jp.exe",
        build_takes_zig: false,
        build_takes_client: true,
        play_has_switch_revision: true,
        art_dir: r"server\client-patch\en-patch\assets\launcher\backgrounds",
        save_file: r"server\saves\active.bin",
        // cdnsv and gamesv (server\scripts\play.ps1)
        ports: &[(20001, false), (20002, false)],
        tc_save: include_bytes!("../assets/tc/azurepro-active.bin"),
        tc_previous: &[],
    },
    GameDef {
        id: "kaysanrooms",
        title: "kaysanrooms",
        subtitle: "CNBetaWin {version} client",
        repo: "https://gitlab.com/na-group9403544/kaysanrooms.git",
        branches: &[
            Branch { name: "main", label: "Main", note: "Voice-pack downloads off" },
            Branch { name: "kaysanroomswithparse", label: "Audio", note: "Voice packs and combat parser" },
        ],
        client_marker: "ZenlessZoneZeroBeta.exe",
        client_hint: "The CNBetaWin{version} folder that contains ZenlessZoneZeroBeta.exe",
        process_name: "ZenlessZoneZeroBeta.exe",
        build_script: r"scripts\build.ps1",
        play_script: r"scripts\Play.ps1",
        stop_script: r"scripts\Stop-Services.ps1",
        build_marker: r"bin\client-patch\kaysan.exe",
        build_takes_zig: true,
        build_takes_client: false,
        play_has_switch_revision: false,
        art_dir: r"assets\launcher\backgrounds",
        save_file: r"runtime\Persistent\LocalStorage\USD_666.bin",
        // dispatch, SDK and asset mirror (TCP); game and control (UDP) - scripts\Start-Services.ps1
        ports: &[(12401, false), (20100, false), (18080, false), (20501, true), (15810, true)],
        tc_save: include_bytes!("../assets/tc/kaysanrooms-USD_666.bin"),
        // 0.1.4–0.1.10 (before Cecilia), then 0.1.11.
        tc_previous: &[
            "c131d9e6e5bbbdba0a2d753d544cfe7a65fb9f9c65be8a600abb4d88b1f1fa29",
            "b531a66d2483b5a4b8f9c68554fdca72a383cbc21ab70359d9c1fd967f7a48a6",
        ],
    },
];

pub fn find(id: &str) -> Result<&'static GameDef, String> {
    GAMES.iter().find(|g| g.id == id).ok_or_else(|| format!("Unknown game '{id}'."))
}

impl GameDef {
    pub fn default_branch(&self) -> &'static str {
        self.branches[0].name
    }
    pub fn has_branch(&self, name: &str) -> bool {
        self.branches.iter().any(|b| b.name == name)
    }
}
