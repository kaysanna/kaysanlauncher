// Browser-only preview data, used when the page runs outside Tauri (vite dev in a browser).
import type { Overview, Prereq } from './api';

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export const mockOverview: Overview = {
  settings: {
    platform: 'windows',
    install_root: 'C:\\Users\\you\\AppData\\Local\\com.kaysanlauncher.app\\servers',
    default_root: 'C:\\Users\\you\\AppData\\Local\\com.kaysanlauncher.app\\servers',
    auto_update: true,
    auto_set_aside: false,
    compress_logs: false,
    root_chosen: true,
    version: '0.1.0',
  },
  setupBusy: null,
  games: [
    {
      id: 'azurepro', title: 'Azurepro', subtitle: 'Azur Promilia · official JP client 1.0.2',
      repo: '', branches: [{ name: 'main', label: 'Main', note: 'Official JP 1.0.2 client' }, { name: 'client-1.1', label: '1.1', note: '1.1 beta client' }], path: '', branch: 'main',
      repo_status: { installed: true, branch: 'main', head: '2552702', head_subject: 'Read the Kibo Innate from gene pos 1 in the build row', head_date: new Date(Date.now() - 3 * 3600e3).toISOString(), behind: 2, ahead: 0, dirty: false },
      changes: [
        { hash: "a1", subject: "Show Kibo genes in the party editor", date: new Date(Date.now()-40*60e3).toISOString(), incoming: true },
        { hash: "a2", subject: "Fix practice arena timer after a relog", date: new Date(Date.now()-90*60e3).toISOString(), incoming: true },
        { hash: "a3", subject: "Read the Kibo Innate from gene pos 1 in the build row", date: new Date(Date.now()-3*3600e3).toISOString(), incoming: false },
        { hash: "a4", subject: "Translate the remaining Settings labels", date: new Date(Date.now()-26*3600e3).toISOString(), incoming: false },
      ],
      save: { exists: true, tc_active: false, tc_outdated: false, latest_backup: null }, needs_build: false, build_secs: null, last_checked: Date.now() - 4 * 60e3, running: false, busy: null,
      client_path: 'D:\\Games\\AZUPRO_JP', client_ok: true, client_hint: 'The official JP game folder that contains GameAssembly.dll', client_marker: 'GameAssembly.dll', client_update: null, preloading: false, inject: [], xxmi: null, slim: null,
    },
    {
      id: 'kaysanrooms', title: 'kaysanrooms', subtitle: 'CNBetaWin 3.5.3 client', repo: '',
      branches: [
        { name: 'main', label: 'Main', note: 'Voice-pack downloads off' },
        { name: 'kaysanroomswithparse', label: 'Audio', note: 'Voice packs and combat parser' },
      ],
      path: '', branch: 'kaysanroomswithparse',
      repo_status: { installed: true, branch: 'kaysanroomswithparse', head: 'a0a9e19', head_subject: 'Restore assist counters in 3.4.5 contribution scores', head_date: new Date(Date.now() - 2 * 86400e3).toISOString(), behind: 0, ahead: 0, dirty: false },
      changes: [],
      save: { exists: true, tc_active: false, tc_outdated: false, latest_backup: null }, needs_build: false, build_secs: null, last_checked: Date.now() - 60e3, running: false, busy: null,
      client_path: 'D:\\Games\\CNBetaWin3.4.5', client_ok: true, client_hint: 'The CNBetaWin3.5.3 folder that contains ZenlessZoneZeroBeta.exe', client_marker: 'ZenlessZoneZeroBeta.exe',
      client_update: { version: '3.5.2', required: '3.5.3', state: 'patch', steps: ['3.5.2 → 3.5.3'], patch_bytes: 1448593457, full_version: '3.5.3', full_bytes: 80531414106, downloaded: false, preload: null }, preloading: false, inject: [], xxmi: 'C:\\Users\\you\\AppData\\Roaming\\XXMI Launcher\\ZZMI\\d3d11.dll',
      slim: { enabled: false, production: null, production_problem: null, active: false, unavailable: null, suggested: 'D:\\Games\\ZZZ slim client', full_client: null },
    },
  ],
};

export const mockPrereqs: Prereq[] = [
  { id: 'git', name: 'Git', purpose: 'Downloads and updates the servers', required: true, ok: true, found: 'git version 2.53.0', problem: null },
  { id: 'zig', name: 'Zig 0.16.0', purpose: 'Compiles the servers and client patches', required: true, ok: true, found: '0.16.0', problem: null },
  { id: 'python', name: 'Python 3.9+', purpose: 'Generates client resources and runs the asset mirror', required: true, ok: true, found: 'Python 3.14.3', problem: null },
  { id: 'node', name: 'Node.js 22+', purpose: 'Exports combat logs', required: true, ok: true, found: 'v24.22.1', problem: null },
];

// ── Tutorial scenes: ?scene=<name> in the browser preview shows one first-run step ──
const scene = typeof location !== 'undefined' ? new URLSearchParams(location.search).get('scene') : null;
const zzz = mockOverview.games[1];
const zzzReady = { version: '3.5.0', required: '3.5.0', state: 'current' as const, steps: [], patch_bytes: 0, full_version: '3.5.0', full_bytes: 0, downloaded: false, preload: null };
const zzzChanges = [
  { hash: 'k1', subject: 'Update the 3.5.0 hotfix to revision 20911196', date: new Date(Date.now() - 50 * 60e3).toISOString(), incoming: true },
  { hash: 'k2', subject: 'Restore 3.5.0 keybindings at login', date: new Date(Date.now() - 5 * 3600e3).toISOString(), incoming: true },
  { hash: 'k3', subject: 'Restore assist counters in contribution scores', date: new Date(Date.now() - 2 * 86400e3).toISOString(), incoming: false },
];
const notInstalled = { installed: false, branch: 'kaysanroomswithparse', head: '', head_subject: '', head_date: '', behind: 0, ahead: 0, dirty: false };
switch (scene) {
  case 'welcome':
    mockOverview.settings.root_chosen = false;
    break;
  case 'setup':
    for (const p of mockPrereqs) if (p.required) Object.assign(p, { ok: false, found: null });
    break;
  case 'install':
    Object.assign(zzz, { repo_status: notInstalled, client_path: null, client_ok: false, client_update: null, changes: [] });
    break;
  case 'installing':
    Object.assign(zzz, { repo_status: notInstalled, client_path: null, client_ok: false, client_update: null, changes: [], busy: 'Downloading and building the servers' });
    break;
  case 'folder':
    Object.assign(zzz, { client_path: null, client_ok: false, client_update: null });
    break;
  case 'get-game':
    // no game folder yet; the launcher knows the server needs 3.5.0 and offers the full client
    Object.assign(zzz, { client_path: null, client_ok: false, client_update: { version: null, required: '3.5.0', state: 'unknown', steps: [], patch_bytes: 0, full_version: '3.5.0', full_bytes: 80477188013, downloaded: false, preload: null } });
    break;
  case 'client-update':
    break; // the default data: client 3.4.5, server needs 3.5.0
  case 'play':
  case 'launcher-update':
    Object.assign(zzz, { client_path: 'D:\\Games\\CNBetaWin3.5.0', client_update: zzzReady });
    break;
  case 'update-play':
    Object.assign(zzz, { client_path: 'D:\\Games\\CNBetaWin3.5.0', client_update: zzzReady, changes: zzzChanges, repo_status: { ...zzz.repo_status, behind: 2 } });
    break;
  case 'playing':
    Object.assign(zzz, { client_path: 'D:\\Games\\CNBetaWin3.5.0', client_update: zzzReady, running: true });
    break;
  // The next client version can be downloaded before the server moves to it.
  case 'preload':
  case 'preloading':
  case 'preloaded':
  case 'preload-update': {
    const bytes = 1448593457;
    const moved = scene === 'preload-update';
    Object.assign(zzz, {
      client_path: 'D:\\Games\\CNBetaWin3.5.2', preloading: scene === 'preloading', running: scene === 'preloading',
      client_update: {
        version: '3.5.2', required: moved ? '3.5.3' : '3.5.2', state: moved ? 'patch' : 'current', steps: moved ? ['3.5.2 → 3.5.3'] : [],
        patch_bytes: moved ? bytes : 0, full_version: '3.5.2', full_bytes: 80468852678, downloaded: moved,
        preload: moved ? null : { version: '3.5.3', bytes, ready: scene === 'preloaded' },
      },
    });
    break;
  }
  // The slim client (beta): the setting on, one being made, one in use, one with an update waiting, one whose production game is gone.
  case 'slim-ready':
  case 'slimming':
  case 'slim':
  case 'slim-update':
  case 'slim-lost': {
    const full = 'D:\\Games\\CNBetaWin3.5.3', made = scene !== 'slim-ready' && scene !== 'slimming';
    Object.assign(zzz, {
      branch: 'main', client_path: made ? zzz.slim!.suggested : full, client_update: { ...zzzReady, version: '3.5.3', required: '3.5.3', full_version: '3.5.3', full_bytes: 80531414106,
        ...(scene === 'slim-update' ? { state: 'patch', version: '3.5.2', steps: ['3.5.2 → 3.5.3'], patch_bytes: 1449551462 } : {}) },
      busy: scene === 'slimming' ? 'Making the slim client' : null,
    });
    Object.assign(zzz.slim!, {
      enabled: true, active: made, production: 'C:\\Program Files\\ZenlessZoneZero Game', full_client: made ? full : null,
      production_problem: scene === 'slim-lost' ? "The production game isn't in this folder any more. Choose it again." : null,
    });
    break;
  }
  // Azurepro (official JP client, no client download in the launcher)
  case 'az-install':
    Object.assign(mockOverview.games[0], { repo_status: { ...notInstalled, branch: 'main' }, client_path: null, client_ok: false, changes: [] });
    break;
  case 'az-folder':
    Object.assign(mockOverview.games[0], { client_path: null, client_ok: false, repo_status: { ...mockOverview.games[0].repo_status, behind: 0 } });
    break;
  case 'az-play':
  case 'az-setaside':
    Object.assign(mockOverview.games[0], { repo_status: { ...mockOverview.games[0].repo_status, behind: 0 }, changes: mockOverview.games[0].changes.map((c) => ({ ...c, incoming: false })) });
    break;
  case 'az-updates':
    break; // the default data: two server updates waiting
}

/** Task events for the preview: the set-aside scene replays the prompt Play shows for a folder the official launcher touched. */
export function mockTaskEvents(fn: (e: any) => void) {
  if (scene === 'az-setaside') {
    setTimeout(() => fn({
      key: 'azurepro', action: 'launch', state: 'confirm_set_aside', phase: null, progress: null, detail: null,
      message: 'This game folder has resources downloaded by the official launcher. They need to be set aside (renamed, nothing is deleted) before the private server can use this folder.',
    }), 1500);
  }
  if (scene === 'preloading') {
    setTimeout(() => fn({
      key: 'kaysanrooms:preload', action: 'client_preload', state: 'running', phase: 'client-download', progress: 42,
      message: 'Downloading the 3.5.2 → 3.5.3 update', detail: '0.57 / 1.35 GiB · 38.2 MB/s',
    }), 500);
  }
  if (scene === 'slimming') {
    setTimeout(() => fn({
      key: 'kaysanrooms', action: 'client_slim', state: 'running', phase: 'client-slim-seed', progress: 37,
      message: 'Reading your current client', detail: '3870 / 10423 files',
    }), 500);
  }
  return () => {};
}
if (scene) mockOverview.games.forEach((g) => { if (!g.busy) g.last_checked = Date.now(); });

/** Launcher self-update state for the preview; only the update scene shows a ready update. */
export function mockUpdateStatus() {
  return scene && scene !== 'launcher-update'
    ? { phase: 'idle', text: '', version: null, progress: 0 }
    : { phase: 'ready', text: 'Update downloaded — Restart now to apply', version: 'v0.2.0', progress: 1 };
}
// Azurepro on its 1.1 branch: its own server folder, not downloaded yet, and no 1.1 game folder chosen.
if (scene === 'az-1.1') {
  const az = mockOverview.games.find((g) => g.id === 'azurepro')!;
  Object.assign(az, {
    branch: 'client-1.1', subtitle: 'Azur Promilia · 1.1 beta client', client_path: null, client_ok: false,
    client_hint: 'The 1.1 beta game folder that contains GameAssembly.dll and AzurPromilia_Data',
    repo_status: { ...az.repo_status, installed: false, branch: 'client-1.1' }, changes: [], needs_build: false,
  });
}
