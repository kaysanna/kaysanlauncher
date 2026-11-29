// Browser-only preview data, used when the page runs outside Tauri (vite dev in a browser).
import type { Overview, Prereq } from './api';

export const inTauri = typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;

export const mockOverview: Overview = {
  settings: {
    install_root: 'C:\\Users\\you\\AppData\\Local\\com.kaysanlauncher.app\\servers',
    default_root: 'C:\\Users\\you\\AppData\\Local\\com.kaysanlauncher.app\\servers',
    auto_update: true,
    auto_set_aside: false,
    root_chosen: true,
    version: '0.1.0',
  },
  setupBusy: null,
  games: [
    {
      id: 'azurepro', title: 'Azurepro', subtitle: 'Azur Promilia · official JP client 1.0.2',
      repo: '', branches: [{ name: 'main', label: 'Main', note: '' }], path: '', branch: 'main',
      repo_status: { installed: true, branch: 'main', head: '2552702', head_subject: 'Read the Kibo Innate from gene pos 1 in the build row', head_date: new Date(Date.now() - 3 * 3600e3).toISOString(), behind: 2, ahead: 0, dirty: false },
      changes: [
        { hash: "a1", subject: "Show Kibo genes in the party editor", date: new Date(Date.now()-40*60e3).toISOString(), incoming: true },
        { hash: "a2", subject: "Fix practice arena timer after a relog", date: new Date(Date.now()-90*60e3).toISOString(), incoming: true },
        { hash: "a3", subject: "Read the Kibo Innate from gene pos 1 in the build row", date: new Date(Date.now()-3*3600e3).toISOString(), incoming: false },
        { hash: "a4", subject: "Translate the remaining Settings labels", date: new Date(Date.now()-26*3600e3).toISOString(), incoming: false },
      ],
      save: { exists: true, tc_active: false, latest_backup: null }, needs_build: false, build_secs: null, last_checked: Date.now() - 4 * 60e3, running: false, busy: null,
      client_path: 'D:\\Games\\AZUPRO_JP', client_ok: true, client_hint: 'The official JP game folder that contains GameAssembly.dll', client_marker: 'GameAssembly.dll', client_update: null,
    },
    {
      id: 'kaysanrooms', title: 'kaysanrooms', subtitle: 'CNBetaWin 3.5.0 client', repo: '',
      branches: [
        { name: 'main', label: 'Main', note: 'Voice-pack downloads off' },
        { name: 'kaysanroomswithparse', label: 'Audio', note: 'Voice packs and combat parser' },
      ],
      path: '', branch: 'kaysanroomswithparse',
      repo_status: { installed: true, branch: 'kaysanroomswithparse', head: 'a0a9e19', head_subject: 'Restore assist counters in 3.4.5 contribution scores', head_date: new Date(Date.now() - 2 * 86400e3).toISOString(), behind: 0, ahead: 0, dirty: false },
      changes: [],
      save: { exists: true, tc_active: false, latest_backup: null }, needs_build: false, build_secs: null, last_checked: Date.now() - 60e3, running: false, busy: null,
      client_path: 'D:\\Games\\CNBetaWin3.4.5', client_ok: true, client_hint: 'The CNBetaWin3.5.0 folder that contains ZenlessZoneZeroBeta.exe', client_marker: 'ZenlessZoneZeroBeta.exe',
      client_update: { version: '3.4.5', required: '3.5.0', state: 'patch', steps: ['3.4.5 → 3.5.0'], patch_bytes: 3060960595, full_version: '3.5.0', full_bytes: 80477188013 },
    },
  ],
};

export const mockPrereqs: Prereq[] = [
  { id: 'git', name: 'Git', purpose: 'Downloads and updates the servers', required: true, ok: true, found: 'git version 2.53.0', problem: null },
  { id: 'zig', name: 'Zig 0.16.0', purpose: 'Compiles the servers and client patches', required: true, ok: true, found: '0.16.0', problem: null },
  { id: 'python', name: 'Python 3.9+', purpose: 'Generates client resources and runs the asset mirror', required: true, ok: true, found: 'Python 3.14.3', problem: null },
  { id: 'node', name: 'Node.js 22+', purpose: 'Combat log exports (optional)', required: false, ok: false, found: null, problem: null },
];
