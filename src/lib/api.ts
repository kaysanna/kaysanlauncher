import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { inTauri, mockOverview, mockPrereqs, mockUpdateStatus, mockTaskEvents } from './mock';

export interface Branch {
  name: string;
  label: string;
  note: string;
  /** Per-branch subtitle, game folder hint and client folder (empty = the game's). */
  subtitle?: string;
  client_hint?: string;
  client_data?: string;
}

export interface RepoStatus {
  installed: boolean;
  branch: string | null;
  head: string | null;
  head_subject: string | null;
  head_date: string | null;
  behind: number;
  ahead: number;
  dirty: boolean;
}

export interface Commit {
  hash: string;
  subject: string;
  date: string;
  incoming: boolean;
}

export interface GameStatus {
  id: string;
  title: string;
  subtitle: string;
  repo: string;
  branches: Branch[];
  path: string;
  branch: string;
  repo_status: RepoStatus;
  changes: Commit[];
  save: { exists: boolean; tc_active: boolean; tc_outdated: boolean; latest_backup: string | null };
  needs_build: boolean;
  build_secs: number | null;
  last_checked: number | null;
  running: boolean;
  busy: string | null;
  client_path: string | null;
  client_ok: boolean;
  client_hint: string;
  client_marker: string;
  client_update: ClientUpdate | null;
  preloading: boolean;
  inject: InjectDll[];
  xxmi: string | null;
  slim: SlimStatus | null;
}

/** The slim game client (beta): reads what it shares with the production game from there. */
export interface SlimStatus {
  enabled: boolean;
  production: string | null;
  /** Why the production folder can't be used. */
  production_problem: string | null;
  /** The chosen game folder is a slim client. */
  active: boolean;
  /** Why a slim client can't be made right now. */
  unavailable: string | null;
  /** Where a new slim client goes unless the player picks another folder. */
  suggested: string;
  /** The full client used before slimming, while it's still on disk. */
  full_client: string | null;
}

export interface InjectDll {
  path: string;
  enabled: boolean;
}

export interface ClientUpdate {
  version: string | null;
  required: string;
  state: 'current' | 'patch' | 'full' | 'newer' | 'unknown' | 'slim';
  steps: string[];
  patch_bytes: number;
  full_version: string | null;
  full_bytes: number | null;
  downloaded: boolean;
  preload: { version: string; bytes: number; ready: boolean } | null;
}

export interface Settings {
  platform: 'windows' | 'linux';
  install_root: string;
  default_root: string;
  auto_update: boolean;
  auto_set_aside: boolean;
  compress_logs: boolean;
  root_chosen: boolean;
  version: string;
}

export interface Overview {
  games: GameStatus[];
  settings: Settings;
  setupBusy: string | null;
}

export interface Prereq {
  id: string;
  name: string;
  purpose: string;
  required: boolean;
  found: string | null;
  ok: boolean;
  problem: string | null;
}

export type TaskState = 'running' | 'done' | 'error' | 'confirm_set_aside';

export interface TaskEvent {
  key: string;
  action: string;
  state: TaskState;
  phase: string | null;
  message: string | null;
  progress: number | null;
  detail: string | null;
}

export interface LogEvent {
  key: string;
  line: string;
}

export interface UpdateStatus {
  phase: 'idle' | 'checking' | 'downloading' | 'ready' | 'installing' | 'current' | 'failed';
  text: string;
  version: string | null;
  progress: number;
}

export interface Artwork {
  path: string;
  name: string;
}

export type Action = 'tc_apply' | 'tc_restore' | 'install' | 'check' | 'update' | 'build' | 'stop' | 'repair' | 'switch' | 'launch' | 'client_update' | 'client_full' | 'client_preload' | 'client_slim' | 'client_slim_repair' | 'client_remove_full';
export type StartOpts = { switch_revision?: boolean; branch?: string; dest?: string };

const realApi = {
  overview: () => invoke<Overview>('overview'),
  start: (game: string, action: Action, opts?: StartOpts) =>
    invoke<void>('start', { game, action, opts: opts ?? null }),
  setClient: (game: string, path: string) => invoke<void>('set_client', { game, path }),
  cancelTask: (key: string) => invoke<void>('cancel_task', { key }),
  saveSettings: (autoUpdate: boolean, autoSetAside: boolean, compressLogs: boolean) =>
    invoke<void>('save_settings', { autoUpdate, autoSetAside, compressLogs }),
  setInject: (game: string, dlls: InjectDll[]) => invoke<void>('set_inject', { game, dlls }),
  setProduction: (game: string, path: string) => invoke<void>('set_production', { game, path }),
  setSlim: (game: string, on: boolean) => invoke<void>('set_slim', { game, on }),
  chooseInstallRoot: (path: string | null) => invoke<void>('choose_install_root', { path }),
  moveInstallRoot: (path: string) => invoke<void>('move_install_root', { path }),
  prereqs: () => invoke<Prereq[]>('get_prereqs'),
  installPrereq: (id: string) => invoke<void>('install_prereq', { id }),
  onTask: (fn: (e: TaskEvent) => void) => listen<TaskEvent>('task', (e) => fn(e.payload)),
  onLog: (fn: (e: LogEvent) => void) => listen<LogEvent>('log', (e) => fn(e.payload)),
  artwork: (game: string) => invoke<Artwork[]>('artwork', { game }),
  artworkFolder: (game: string) => invoke<string>('artwork_folder', { game }),
  updateStatus: () => invoke<UpdateStatus>('self_update_status'),
  updateCheck: () => invoke<void>('self_update_check'),
  updateRestart: () => invoke<void>('self_update_restart'),
  onUpdate: (fn: (s: UpdateStatus) => void) => listen<UpdateStatus>('self-update', (e) => fn(e.payload)),
};

const noop = async () => () => {};
const previewApi: typeof realApi = {
  overview: async () => structuredClone(mockOverview),
  start: async () => {},
  setClient: async () => {},
  cancelTask: async () => {},
  saveSettings: async (auto_update: boolean, auto_set_aside: boolean, compress_logs: boolean) => {
    Object.assign(mockOverview.settings, { auto_update, auto_set_aside, compress_logs });
  },
  setInject: async (game: string, dlls: InjectDll[]) => {
    const g = mockOverview.games.find((x) => x.id === game);
    if (g) g.inject = structuredClone(dlls);
  },
  setProduction: async (game: string, path: string) => {
    const s = mockOverview.games.find((x) => x.id === game)?.slim;
    if (s) Object.assign(s, { production: path, production_problem: null });
  },
  setSlim: async (game: string, on: boolean) => {
    const s = mockOverview.games.find((x) => x.id === game)?.slim;
    if (s) s.enabled = on;
  },
  chooseInstallRoot: async () => {},
  moveInstallRoot: async () => {},
  prereqs: async () => structuredClone(mockPrereqs),
  installPrereq: async () => {},
  onTask: (async (fn: any) => mockTaskEvents(fn)) as any,
  onLog: noop as any,
  artwork: async () => [],
  artworkFolder: async () => '',
  updateStatus: async () => mockUpdateStatus() as any,
  updateCheck: async () => {},
  updateRestart: async () => {},
  onUpdate: noop as any,
};

export const api = inTauri ? realApi : previewApi;
