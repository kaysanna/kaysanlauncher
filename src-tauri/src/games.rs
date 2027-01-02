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
    /// Subtitle under the title on this branch; empty uses the game's.
    pub subtitle: &'static str,
    /// What to pick as the game folder on this branch; empty uses the game's.
    pub client_hint: &'static str,
    /// Folder that only this branch's client has (on top of `client_marker`), so a
    /// folder of another client version is turned down; empty checks nothing more.
    pub client_data: &'static str,
    /// This branch's own TC standard save; None uses the game's.
    #[serde(skip)]
    pub tc: Option<TcSave>,
}

/// A TC standard save shipped with the launcher.
#[derive(Clone, Copy)]
pub struct TcSave {
    pub bytes: &'static [u8],
    /// SHA-256 (hex) of earlier TC standard saves, so a player still on one gets it
    /// upgraded in place rather than set aside as if it were their own save.
    pub previous: &'static [&'static str],
}

pub struct GameDef {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub repo: &'static str,
    pub branches: &'static [Branch],
    /// Each branch is its own checkout with its own game folder, saves and build,
    /// instead of one checkout switched between branches.
    pub branch_folders: bool,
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
    pub tc: TcSave,
    /// Has a slim client that reads from the production game (see `slim.rs`).
    pub slim: bool,
}

pub const GAMES: &[GameDef] = &[
    GameDef {
        id: "azurepro",
        title: "Azurepro",
        subtitle: "Azur Promilia · official JP client 1.0.2",
        repo: "https://gitlab.com/na-group9403544/azurepro.git",
        branches: &[
            Branch {
                name: "main",
                label: "Main",
                note: "Official JP 1.0.2 client",
                subtitle: "Azur Promilia · official JP client 1.0.2",
                client_hint: "The official JP 1.0.2 game folder that contains GameAssembly.dll and AzurPromiliaJP_Data",
                client_data: "AzurPromiliaJP_Data",
                tc: None,
            },
            Branch {
                name: "client-1.1",
                label: "1.1",
                note: "1.1 beta client",
                subtitle: "Azur Promilia · 1.1 beta client",
                client_hint: "The 1.1 beta game folder that contains GameAssembly.dll and AzurPromilia_Data",
                client_data: "AzurPromilia_Data",
                tc: Some(TcSave {
                    bytes: include_bytes!("../assets/tc/azurepro-1.1-active.bin"),
                    // 0.1.28 and 0.1.29 offered Main's save here (no 1.1 characters).
                    previous: &["44b021c4d9a6e59f679386e4525aaf3477025e8f4cfe6191ac5d434ce313f95c"],
                }),
            },
        ],
        branch_folders: true,
        client_marker: "GameAssembly.dll",
        client_hint: "The official JP game folder that contains GameAssembly.dll",
        process_name: "Azurepro.exe",
        build_script: "server/scripts/build.ps1",
        play_script: "server/scripts/play.ps1",
        stop_script: "server/scripts/stop-servers.ps1",
        // Client-specific (Chiyo) resources are prepared by play.ps1 itself, so the
        // plain server binary is the marker for a finished build.
        build_marker: "server/zig-out/bin/zetsa-gamesv-jp.exe",
        build_takes_zig: false,
        build_takes_client: true,
        play_has_switch_revision: true,
        art_dir: "server/client-patch/en-patch/assets/launcher/backgrounds",
        save_file: "server/saves/active.bin",
        // cdnsv and gamesv (server\scripts\play.ps1)
        ports: &[(20001, false), (20002, false)],
        tc: TcSave { bytes: include_bytes!("../assets/tc/azurepro-active.bin"), previous: &[] },
        slim: false,
    },
    GameDef {
        id: "kaysanrooms",
        title: "kaysanrooms",
        subtitle: "CNBetaWin {version} client",
        repo: "https://gitlab.com/j4rv/kaysanrooms.git",
        branches: &[
            Branch { name: "main", label: "Main", note: "Voice-pack downloads off", subtitle: "", client_hint: "", client_data: "", tc: None },
            Branch { name: "kaysanroomswithparse", label: "Audio", note: "Voice packs and combat parser", subtitle: "", client_hint: "", client_data: "", tc: None },
        ],
        branch_folders: false,
        client_marker: "ZenlessZoneZeroBeta.exe",
        client_hint: "The CNBetaWin{version} folder that contains ZenlessZoneZeroBeta.exe",
        process_name: "ZenlessZoneZeroBeta.exe",
        build_script: "scripts/build.ps1",
        play_script: "scripts/Play.ps1",
        stop_script: "scripts/Stop-Services.ps1",
        build_marker: "bin/client-patch/kaysan.exe",
        build_takes_zig: true,
        build_takes_client: false,
        play_has_switch_revision: false,
        art_dir: "assets/launcher/backgrounds",
        save_file: "runtime/Persistent/LocalStorage/USD_666.bin",
        // dispatch, SDK and asset mirror (TCP); game and control (UDP) - scripts\Start-Services.ps1
        ports: &[(12401, false), (20100, false), (18080, false), (20501, true), (15810, true)],
        tc: TcSave {
            bytes: include_bytes!("../assets/tc/kaysanrooms-USD_666.bin"),
            // 0.1.4–0.1.10 (before Cecilia), then 0.1.11.
            previous: &[
                "c131d9e6e5bbbdba0a2d753d544cfe7a65fb9f9c65be8a600abb4d88b1f1fa29",
                "b531a66d2483b5a4b8f9c68554fdca72a383cbc21ab70359d9c1fd967f7a48a6",
            ],
        },
        slim: true,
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
    pub fn branch_def(&self, name: &str) -> Option<&'static Branch> {
        self.branches.iter().find(|b| b.name == name)
    }

    /// Linux POSIX counterpart for a kaysanrooms script. Azurepro keeps using
    /// its existing PowerShell entry points until they are ported.
    #[cfg(target_os = "linux")]
    pub fn linux_script(&self, script: &str) -> Option<&'static str> {
        if self.id != "kaysanrooms" {
            return None;
        }
        match script {
            "scripts/build.ps1" => Some("scripts/build.sh"),
            "scripts/Play.ps1" => Some("scripts/Play.sh"),
            "scripts/Stop-Services.ps1" => Some("scripts/Stop-Services.sh"),
            _ => None,
        }
    }
    /// The TC standard save for a branch: its own, or else the game's.
    pub fn tc_for(&self, branch: &str) -> TcSave {
        self.branch_def(branch).and_then(|b| b.tc).unwrap_or(self.tc)
    }
    /// Folder name of a branch's checkout under the server folder. The first branch keeps
    /// the plain game id, so installs from before branch folders stay where they are.
    pub fn folder(&self, branch: &str) -> String {
        if self.branch_folders && branch != self.default_branch() {
            format!("{}-{}", self.id, branch)
        } else {
            self.id.to_string()
        }
    }
    /// Every checkout folder this game can have.
    pub fn folders(&self) -> Vec<String> {
        if self.branch_folders {
            self.branches.iter().map(|b| self.folder(b.name)).collect()
        } else {
            vec![self.id.to_string()]
        }
    }
}
