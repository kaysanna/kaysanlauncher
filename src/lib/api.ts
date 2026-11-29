import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { inTauri, mockOverview, mockPrereqs } from './mock';

export interface Branch {
  name: string;
  label: string;
  note: string;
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
  save: { exists: boolean; tc_active: boolean; latest_backup: string | null };
  needs_build: boolean;
  build_secs: number | null;
  last_checked: number | null;
  running: boolean;
  busy: string | null;
  client_path: string | null;
  client_ok: boolean;
  client_hint: string;
  client_marker: string;
}

export interface Settings {
  install_root: string;
  default_root: string;
  auto_update: boolean;
  auto_set_aside: boolean;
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

export type Action = 'tc_apply' | 'tc_restore' | 'install' | 'check' | 'update' | 'build' | 'stop' | 'repair' | 'switch' | 'launch';

const realApi = {
  overview: () => invoke<Overview>('overview'),
  start: (game: string, action: Action, opts?: { switch_revision?: boolean; branch?: string }) =>
    invoke<void>('start', { game, action, opts: opts ?? null }),
  setClient: (game: string, path: string) => invoke<void>('set_client', { game, path }),
  saveSettings: (autoUpdate: boolean, autoSetAside: boolean) => invoke<void>('save_settings', { autoUpdate, autoSetAside }),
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
  saveSettings: async () => {},
  chooseInstallRoot: async () => {},
  moveInstallRoot: async () => {},
  prereqs: async () => structuredClone(mockPrereqs),
  installPrereq: async () => {},
  onTask: noop as any,
  onLog: noop as any,
  artwork: async () => [],
  artworkFolder: async () => '',
  updateStatus: async () => ({ phase: 'ready', text: 'Update downloaded — Restart now to apply', version: 'v0.2.0', progress: 1 }),
  updateCheck: async () => {},
  updateRestart: async () => {},
  onUpdate: noop as any,
};

export const api = inTauri ? realApi : previewApi;
