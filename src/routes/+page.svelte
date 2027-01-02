<script lang="ts">
  import '$lib/liquid-glass.css';
  import '$lib/app.css';
  import { onMount, tick } from 'svelte';
  import { open as pickFolder } from '@tauri-apps/plugin-dialog';
  import { openPath, openUrl } from '@tauri-apps/plugin-opener';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { glass } from '$lib/glass';
  import Backdrop from '$lib/Backdrop.svelte';
  import { artworkFor, artSrc } from '$lib/art';
  import { artPrefs, isShown, setShown, setAll, setInterval as setArtInterval } from '$lib/artprefs.svelte';
  import type { Artwork } from '$lib/api';
  import azIcon from '$lib/icons/az.png';
  import ksIcon from '$lib/icons/ks.png';
  import { api, type Overview, type GameStatus, type Prereq, type Action, type UpdateStatus, type StartOpts, type InjectDll } from '$lib/api';
  import { inTauri } from '$lib/mock';

  type View = 'game' | 'setup' | 'settings';
  type Toast = { id: number; kind: 'ok' | 'error' | 'info'; text: string };
  type Confirm = { title: string; body: string; okLabel: string; danger?: boolean; remember?: string; other?: { label: string; run: () => void }; run: (remember: boolean) => void };

  const win = inTauri ? getCurrentWindow() : null;

  /** Companion apps' download pages (latest GitHub release), opened in the default browser. */
  const LIVEMETER_URL = 'https://github.com/kaysanna/livemeter/releases/latest';
  const AZURECTL_URL = 'https://github.com/kaysanna/azurectl/releases/latest';
  /** Beta Deadly Assault and Shiyu Defense runs players upload to endgame.moe. */
  const BETA_RUNS_URL = 'https://endgame.moe/beta-runs';
  const COMPANIONS = [
    { name: 'LiveMeter', purpose: 'Damage meter, combat reports and editors for characters, Drive Discs and Deadly Assault', url: LIVEMETER_URL },
    { name: 'AzureCTL', purpose: 'Admin controls for the Azurepro server: characters, gear, Anima, Kibo and World Difficulty', url: AZURECTL_URL },
  ];
  // Extra DLLs (XXMI and the like) loaded into the game when it starts.
  let injGame = $state(load('game', 'azurepro'));
  const fileName = (p: string) => p.split(/[\\/]/).pop() ?? p;
  async function saveInject(game: string, dlls: InjectDll[]) {
    try {
      await api.setInject(game, dlls);
      await refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }
  async function addDll(g: GameStatus) {
    const picked = await pickFolder({ multiple: false, title: `${g.title}: choose a DLL to load into the game`, filters: [{ name: 'DLL', extensions: ['dll'] }] });
    if (typeof picked === 'string') saveInject(g.id, [...g.inject, { path: picked, enabled: true }]);
  }
  const isXxmi = (p: string) => /[\\/]zzmi[\\/]d3d11\.dll$/i.test(p);
  /** Adds XXMI's ZZMI DLL: from its usual folder, or from the folder the player points at. */
  async function addXxmi(g: GameStatus) {
    let dll = g.xxmi;
    if (!dll) {
      const picked = await pickFolder({ directory: true, title: 'XXMI Launcher was not in its usual folder. Choose your XXMI Launcher folder' });
      if (typeof picked !== 'string') return;
      const base = picked.replace(/[\\/]+$/, '');
      dll = /[\\/]zzmi$/i.test(base) ? `${base}\\d3d11.dll` : `${base}\\ZZMI\\d3d11.dll`;
    }
    saveInject(g.id, [...g.inject, { path: dll, enabled: true }]);
  }
  function openDownload(url: string) {
    if (inTauri) openUrl(url).catch((e) => toast('error', String(e)));
    else window.open(url, '_blank', 'noopener');
  }
  const CHECK_EVERY_MS = 15 * 60 * 1000;

  let ov = $state<Overview | null>(null);
  let selected = $state(load('game', 'azurepro'));
  let view = $state<View>('game');
  let logs = $state<Record<string, string[]>>({});
  let phases = $state<Record<string, string | null>>({});
  let toasts = $state<Toast[]>([]);
  let prereqs = $state<Prereq[]>([]);
  let confirm = $state<Confirm | null>(null);
  let rememberChoice = $state(false);
  let showLog = $state(false);
  let showArt = $state(load('art', '1') === '1');
  let artKey = $state(0);
  let moving = $state(false);
  // Current phase per task key, and when it began, for the progress bar.
  let phaseInfo = $state<Record<string, { phase: string; since: number } | null>>({});
  let now = $state(Date.now());
  // Real progress reported by the backend (client downloads, extracting, patching).
  let taskProg = $state<Record<string, { pct: number; detail: string | null } | null>>({});
  // Typical first-build times measured on a mid-range PC; replaced by this PC's own
  // last build time once one has finished. Used only to pace the bar, never shown.
  const TYPICAL_BUILD_SECS: Record<string, number> = { azurepro: 140, kaysanrooms: 55 };

  function progress(g: GameStatus): number | null {
    const info = phaseInfo[g.id];
    if (!info) return null;
    if (info.phase.startsWith('client-')) {
      const tp = taskProg[g.id];
      if (tp) return Math.floor(tp.pct);
      return info.phase === 'client-prepare' || info.phase.startsWith('client-slim') ? null : 0;
    }
    if (info.phase === 'download') {
      const lines = (logs[g.id] ?? []).slice(-6).reverse();
      for (const l of lines) {
        const recv = l.match(/Receiving objects:\s+(\d+)%/);
        if (recv) return Math.round(+recv[1] * 0.85);
        const res = l.match(/(?:Resolving deltas|Updating files):\s+(\d+)%/);
        if (res) return Math.round(85 + +res[1] * 0.15);
      }
      return 1;
    }
    if (info.phase === 'build') {
      const expected = (g.build_secs ?? TYPICAL_BUILD_SECS[g.id] ?? 90) * 1000;
      const t = now - info.since;
      if (t <= expected) return Math.round((t / expected) * 95);
      // Running long: creep from 95 toward 99, never claiming completion early.
      return Math.round(95 + 4 * (1 - Math.exp(-(t - expected) / expected)));
    }
    return null;
  }
  type InfoLayout = 'cards' | 'line' | 'bar' | 'drawer' | 'hover';
  let layout = $state<InfoLayout>((load('info-layout', 'line') as InfoLayout));
  let caption = $state(load('art-caption', '0') === '1');
  let artAlive = $state(load('art-alive', '0') === '1');
  let artName = $state<string | null>(null);
  let drawerOpen = $state(false);
  let whatsNewOpen = $state(false);
  function setLayout(l: InfoLayout) { layout = l; drawerOpen = false; whatsNewOpen = false; remember('info-layout', l); }
  let theme = $state(document.documentElement.dataset.theme ?? 'dark');
  let artGame = $state(load('game', 'azurepro'));
  let galleryKey = $state(0);
  let galleryArt = $state<Artwork[]>([]);
  $effect(() => {
    const id = artGame;
    galleryKey;
    if (view !== 'settings') return;
    let cancelled = false;
    artworkFor(id).then((list) => { if (!cancelled) galleryArt = list; }).catch(() => {});
    return () => { cancelled = true; };
  }); // bump to reload artwork (after install or adding images)
  let logEl = $state<HTMLElement | null>(null);
  let upd = $state<UpdateStatus>({ phase: 'idle', text: '', version: null, progress: 0 });
  async function restartForUpdate() {
    try { await api.updateRestart(); } catch (e) { toast('error', String(e)); }
  }
  let anyBusy = $derived(!!ov && (ov.games.some((g) => g.busy || g.running || g.preloading) || !!ov.setupBusy));
  let silent = new Set<string>(); // background update checks that shouldn't toast
  let toastId = 0;

  let game = $derived(ov?.games.find((g) => g.id === selected) ?? ov?.games[0] ?? null);
  let missingRequired = $derived(prereqs.filter((p) => p.required && !p.ok));

  // The popups wait until the launcher knows whether it opens on Setup, and while Setup is
  // open, so new players finish setup first.
  let setupDecided = $state(false);
  // One-time heads-up about LiveMeter, shown once to every player (not tied to a version,
  // so skipping a release doesn't skip it).
  let introDismissed = $state(load('livemeter-intro', '0') === '1');
  let showIntro = $derived(!introDismissed && !!ov && setupDecided && view !== 'setup' && upd.phase !== 'installing');
  function closeIntro(download: boolean) {
    introDismissed = true;
    remember('livemeter-intro', '1');
    if (download) openDownload(LIVEMETER_URL);
  }

  // One-time heads-up about Beta Runs on endgame.moe, shown once to every player.
  let runsDismissed = $state(load('beta-runs-intro', '0') === '1');
  let showRunsIntro = $derived(!runsDismissed && !!ov && setupDecided && view !== 'setup' && !showIntro && upd.phase !== 'installing');
  function closeRunsIntro(open: boolean) {
    runsDismissed = true;
    remember('beta-runs-intro', '1');
    if (open) openDownload(BETA_RUNS_URL);
  }

  /** Stack a column of chips widest first. Re-sorts when a chip is added, removed or changes size. */
  function longestFirst(node: HTMLElement) {
    const sort = () => {
      const kids = [...node.children] as HTMLElement[];
      kids
        .map((k) => [k, k.getBoundingClientRect().width] as const)
        .sort((a, b) => b[1] - a[1])
        .forEach(([k], i) => (k.style.order = String(i)));
    };
    const sizes = new ResizeObserver(sort);
    const watch = () => {
      sizes.disconnect();
      for (const k of node.children) sizes.observe(k);
      sort();
    };
    const list = new MutationObserver(watch);
    list.observe(node, { childList: true });
    watch();
    return { destroy: () => { sizes.disconnect(); list.disconnect(); } };
  }

  /** Last part of a folder path: `D:\Games\CNBetaWin3.5.3` → `CNBetaWin3.5.3`. */
  /** Folder and version share one chip when the client menu is there to show the path. */
  function oneClientChip(g: GameStatus) {
    return g.client_ok && !!g.client_update && !clientOutdated(g);
  }
  function folderName(path: string | null) {
    return path?.split(/[\\/]/).filter(Boolean).pop() ?? '';
  }

  function load(key: string, fallback: string) {
    try { return localStorage.getItem(key) ?? fallback; } catch { return fallback; }
  }
  function remember(key: string, value: string) {
    try { localStorage.setItem(key, value); } catch {}
  }

  // Refreshes can overlap (a quick action finishes while the one started with it is still
  // reading). Only the newest result is shown, so an older read can't put back stale state.
  let refreshSeq = 0;
  async function refresh() {
    const seq = ++refreshSeq;
    try {
      const next = await api.overview();
      if (seq === refreshSeq) ov = next;
    } catch (e) {
      if (seq === refreshSeq) toast('error', String(e));
    }
  }
  async function refreshPrereqs() {
    try { prereqs = await api.prereqs(); } catch (e) { toast('error', String(e)); }
  }

  function toast(kind: Toast['kind'], text: string) {
    const id = ++toastId;
    toasts = [...toasts, { id, kind, text }];
    setTimeout(() => (toasts = toasts.filter((t) => t.id !== id)), kind === 'error' ? 9000 : 5000);
  }

  function pushLog(key: string, line: string) {
    const list = logs[key] ?? [];
    // git progress rewrites its line ("Receiving objects: 41%"); keep only the latest.
    const prev = list[list.length - 1];
    const stem = (s: string) => s.replace(/\d+%.*$/, '');
    if (prev && /\d+%/.test(line) && /\d+%/.test(prev) && stem(prev) === stem(line)) list[list.length - 1] = line;
    else list.push(line);
    if (list.length > 2000) list.splice(0, list.length - 2000);
    logs[key] = list;
    if (showLog && key === selected) tick().then(() => logEl?.scrollTo({ top: logEl.scrollHeight }));
  }

  async function run(g: GameStatus, action: Action, opts?: StartOpts) {
    try {
      logs[g.id] = [...(logs[g.id] ?? []), `── ${new Date().toLocaleTimeString()} · ${action} ──`];
      await api.start(g.id, action, opts);
      refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }

  async function chooseClient(g: GameStatus) {
    const picked = await pickFolder({ directory: true, title: `${g.title}: ${g.client_hint}` });
    if (typeof picked !== 'string') return;
    try {
      await api.setClient(g.id, picked);
      toast('ok', 'Game folder saved.');
      refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }

  function backgroundChecks() {
    for (const g of ov?.games ?? []) {
      if (g.repo_status.installed && !g.busy && !g.running) {
        silent.add(g.id);
        api.start(g.id, 'check').catch(() => silent.delete(g.id));
      }
    }
  }

  function primary(g: GameStatus) {
    const r = g.repo_status;
    if (g.busy) return { label: phases[g.id] ?? g.busy, busy: true, act: () => {} };
    if (g.running) return { label: 'Playing', busy: false, disabled: true, act: () => {} };
    if (missingRequired.length) return { label: 'Finish setup', act: () => (view = 'setup') };
    // An older client than the server needs comes first, whether or not the server
    // is installed: patch it, or install a fresh client somewhere else.
    const cu = g.client_update;
    if (g.client_ok && cu?.state === 'patch') {
      return { label: 'Update client', act: () => askClientUpdate(g), alt: cu.full_bytes && !g.slim?.active ? { label: 'Install new client', act: () => askFullClient(g) } : undefined };
    }
    if (g.client_ok && cu?.state === 'full') return { label: 'Install new client', act: () => askFullClient(g) };
    if (!r.installed) return { label: 'Install', act: () => run(g, 'install') };
    if (!g.client_ok) return { label: 'Choose game folder', act: () => chooseClient(g) };
    const autoUpdate = ov?.settings.auto_update ?? true;
    if (autoUpdate && (r.behind > 0 || r.ahead > 0) && !r.dirty) return { label: 'Update & Play', act: () => run(g, 'launch') };
    if (g.needs_build) return { label: 'Build & Play', act: () => run(g, 'launch') };
    return { label: 'Play', act: () => run(g, 'launch') };
  }

  function status(g: GameStatus): { text: string; tone: 'ok' | 'warn' | 'info' | 'muted' } {
    const r = g.repo_status;
    if (!r.installed) return { text: 'Not installed', tone: 'muted' };
    if (g.running) return { text: 'Game running', tone: 'ok' };
    if (r.dirty) return { text: 'Needs repair', tone: 'warn' };
    if (r.ahead > 0) return { text: 'Update available', tone: 'info' };
    if (r.behind > 0) return { text: `${r.behind} update${r.behind === 1 ? '' : 's'} available`, tone: 'info' };
    if (g.needs_build) return { text: 'Needs build', tone: 'info' };
    return { text: 'Up to date', tone: 'ok' };
  }

  function ago(iso: string | number | null) {
    if (!iso) return '';
    const s = Math.round((Date.now() - new Date(iso).getTime()) / 1000);
    if (s < 60) return 'just now';
    const units: [number, string][] = [[60, 'minute'], [3600, 'hour'], [86400, 'day'], [2592000, 'month']];
    let pick = units[0];
    for (const u of units) if (s >= u[0]) pick = u;
    const n = Math.floor(s / pick[0]);
    return `${n} ${pick[1]}${n === 1 ? '' : 's'} ago`;
  }

  function select(id: string) {
    selected = id;
    view = 'game';
    remember('game', id);
  }

  function askRepair(g: GameStatus) {
    confirm = {
      title: 'Repair server files?',
      body: `This resets ${g.title}'s server files to exactly what's on GitLab and rebuilds. Your saves, logs and game folder are not touched, but any edits you made to the server's source files are discarded.`,
      okLabel: 'Repair',
      danger: true,
      run: () => run(g, 'repair'),
    };
  }

  function switchBranch(g: GameStatus, name: string) {
    if (name === g.branch || g.busy) return;
    if (g.running) return toast('error', `Close ${g.title} before switching.`);
    if (!g.repo_status.installed) {
      // Not cloned yet: just remember the choice; install will use it.
      run(g, 'switch', { branch: name });
      return;
    }
    run(g, 'switch', { branch: name });
  }

  const gib = (b: number) => `${(b / 1024 ** 3).toFixed(2)} GiB`;
  const CANCELLABLE = ['client-download', 'client-verify', 'client-extract', 'client-remove'];
  const cancellable = (phase = '') => CANCELLABLE.includes(phase) || phase.startsWith('client-slim');

  function askClientUpdate(g: GameStatus) {
    clientMenu = false;
    const cu = g.client_update;
    if (!cu) return;
    confirm = {
      title: `Update the game client to ${cu.required}?`,
      body: `${cu.downloaded ? `The ${cu.steps.join(', ')} update is already downloaded. This applies it to` : `Downloads the ${cu.steps.join(', ')} update (${gib(cu.patch_bytes)}) and applies it to`} ${g.client_path}. The game and servers are closed first${g.slim?.active ? '' : ' and read-only game files are made writable'}. The update file is deleted once it's applied, and a stopped download resumes where it left off.`,
      okLabel: 'Update game',
      run: () => run(g, 'client_update'),
    };
  }

  const preloadKey = (g: GameStatus) => `${g.id}:preload`;
  function preloadClient(g: GameStatus) {
    clientMenu = false;
    run(g, 'client_preload');
  }

  async function askFullClient(g: GameStatus) {
    clientMenu = false;
    const cu = g.client_update;
    if (!cu?.full_bytes) return;
    const picked = await pickFolder({ directory: true, title: `Where should the ${cu.full_version} client go?` });
    if (typeof picked !== 'string') return;
    confirm = {
      title: `Download the full ${cu.full_version} client?`,
      body: `Downloads ${gib(cu.full_bytes)} into ${picked} and extracts it there, so about ${gib(cu.full_bytes * 2)} of free space is needed until the download is deleted after extracting. The new folder becomes this game's folder. You can cancel and resume later.`,
      okLabel: 'Download',
      run: () => run(g, 'client_full', { dest: picked }),
    };
  }

  // ── slim game client (beta) ──
  async function chooseProduction(g: GameStatus) {
    const picked = await pickFolder({ directory: true, title: 'Choose the folder of your normal Zenless Zone Zero install' });
    if (typeof picked !== 'string') return;
    try {
      await api.setProduction(g.id, picked);
    } catch (e) {
      toast('error', String(e));
    }
    refresh();
  }
  async function setSlim(g: GameStatus, box: HTMLInputElement) {
    const on = box.checked;
    try {
      await api.setSlim(g.id, on);
    } catch (e) {
      box.checked = !on;
      toast('error', String(e));
    }
    refresh();
  }
  /** Starts a client task from Settings and shows the page its progress is on. */
  function runShown(g: GameStatus, action: Action, opts?: StartOpts) {
    select(g.id);
    run(g, action, opts);
  }
  function askSlim(g: GameStatus, dest?: string) {
    clientMenu = false;
    const to = dest ?? g.slim!.suggested;
    confirm = {
      title: 'Slim your game client? (beta)',
      body: g.client_ok
        ? `This makes a slim copy in ${to} and switches the launcher to it. ${g.client_path} is only read, not changed, and stays until you delete it. It needs about 9 GiB of free space on that drive for now, and takes a while because both games are read in full.`
        : `This makes a slim client in ${to}. Everything your production game doesn't have is downloaded, about 8 GiB. You can cancel and continue later.`,
      okLabel: 'Slim my install',
      other: { label: 'Another folder…', run: async () => {
        const picked = await pickFolder({ directory: true, title: 'Choose an empty folder for the slim client' });
        if (typeof picked === 'string') askSlim(g, picked);
      } },
      run: () => runShown(g, 'client_slim', { dest: to }),
    };
  }
  function askRemoveFull(g: GameStatus) {
    confirm = {
      title: 'Delete the full client?',
      body: `This permanently deletes the game files in ${g.slim!.full_client}. The slim client is checked first. Files that aren't part of the game, such as combat logs, stay there. To go back to a full client later, you'd have to download it again.`,
      okLabel: 'Delete game files',
      danger: true,
      run: () => runShown(g, 'client_remove_full'),
    };
  }
  async function useFullAgain(g: GameStatus) {
    try {
      await api.setClient(g.id, g.slim!.full_client!);
      toast('ok', 'Using your full client again. The slim one is kept.');
    } catch (e) {
      toast('error', String(e));
    }
    refresh();
  }

  const clientOutdated = (g: GameStatus) =>
    g.client_ok && (g.client_update?.state === 'patch' || g.client_update?.state === 'full');

  let clientMenu = $state(false);
  // Opens below a button near the top, above one in the action bar.
  let clientMenuPos = $state<{ x: number; top?: number; bottom?: number }>({ x: 0 });
  function toggleClientMenu(btn: HTMLElement) {
    if (clientMenu) { clientMenu = false; return; }
    const r = btn.getBoundingClientRect();
    const x = Math.max(12, Math.min(window.innerWidth - 312, r.left + r.width / 2 - 150));
    clientMenuPos = r.top > window.innerHeight / 2 ? { x, bottom: window.innerHeight - r.top + 12 } : { x, top: r.bottom + 8 };
    clientMenu = true;
  }

  async function saveSettings(patch: Partial<{ auto_update: boolean; auto_set_aside: boolean; compress_logs: boolean }>) {
    if (!ov) return;
    const s = ov.settings;
    try {
      await api.saveSettings(patch.auto_update ?? s.auto_update, patch.auto_set_aside ?? s.auto_set_aside, patch.compress_logs ?? s.compress_logs);
      await refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }

  // First startup: where to clone the servers.
  let firstRunPath = $state<string | null>(null);
  async function pickFirstRun() {
    const picked = await pickFolder({ directory: true, title: 'Where should the server files go?' });
    if (typeof picked === 'string') firstRunPath = picked;
  }
  async function confirmFirstRun() {
    try {
      await api.chooseInstallRoot(firstRunPath);
      await refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }

  // One button checks both: the launcher (GitHub release) and this game's server (GitLab).
  function checkAll(g: GameStatus) {
    api.updateCheck().catch(() => {});
    if (g.repo_status.installed) run(g, 'check');
    else toast('info', 'Checking for launcher updates…');
  }

  let saveMenu = $state(false);
  let menuPos = $state({ x: 0, y: 0 });
  // The action bar clips to its rounded shape, so the menu is drawn outside it,
  // anchored above the button.
  function toggleSaveMenu(btn: HTMLElement) {
    if (saveMenu) { saveMenu = false; return; }
    const r = btn.getBoundingClientRect();
    menuPos = { x: Math.max(12, r.left + r.width / 2 - 140), y: window.innerHeight - r.top + 12 };
    saveMenu = true;
  }
  function askTcSwap(g: GameStatus) {
    saveMenu = false;
    const file = g.id === 'azurepro' ? 'active.bin' : 'USD_666.bin';
    if (g.save.tc_outdated) {
      confirm = {
        title: 'Update the TC standard save?',
        body: `An older version of the TC standard save is in use. It's replaced with the current one (it has none of your own progress). Your own save stays set aside, so Swap back still returns to it.`,
        okLabel: 'Update',
        run: () => run(g, 'tc_apply'),
      };
      return;
    }
    confirm = {
      title: 'Use the TC standard save?',
      body: `The servers are stopped and ${file} is swapped for the TC standard save. Your save is kept as ${file}.beforetcswap<time>, which the server ignores, and you can swap back any time.`,
      okLabel: 'Swap saves',
      run: () => run(g, 'tc_apply'),
    };
  }
  function askTcRestore(g: GameStatus) {
    saveMenu = false;
    confirm = {
      title: 'Swap back to your save?',
      body: `${g.save.latest_backup} becomes the live save again. The TC save in use now is kept as an .aftertcswap<time> file.`,
      okLabel: 'Swap back',
      run: () => run(g, 'tc_restore'),
    };
  }

  async function moveInstallRoot() {
    if (!ov) return;
    const picked = await pickFolder({ directory: true, title: 'Move the server files to…' });
    if (typeof picked !== 'string') return;
    const from = ov.settings.install_root;
    confirm = {
      title: 'Move server files?',
      body: `Everything moves from ${from} to ${picked}, including saves, logs and builds. Servers are stopped first. This can take a few minutes for large folders.`,
      okLabel: 'Move',
      run: async () => {
        try {
          await api.moveInstallRoot(picked);
        } catch (e) {
          toast('error', String(e));
        }
      },
    };
  }

  function setTheme(t: 'light' | 'dark') {
    document.documentElement.dataset.theme = t;
    theme = t;
    remember('theme', t);
  }

  onMount(() => {
    const unsub: (() => void)[] = [];
    api.onLog((e) => pushLog(e.key.replace(/:preload$/, ''), e.line)).then((u) => unsub.push(u));
    api
      .onTask((e) => {
        if (e.key === 'move') moving = e.state === 'running';
        if (e.state === 'running') {
          if (e.message) phases[e.key] = e.message;
          if (e.phase && phaseInfo[e.key]?.phase !== e.phase) {
            phaseInfo[e.key] = { phase: e.phase, since: Date.now() };
            taskProg[e.key] = null;
          }
          if (e.progress !== null && e.progress !== undefined) {
            taskProg[e.key] = { pct: e.progress, detail: e.detail };
            return; // progress ticks don't need a full refresh
          }
          refresh();
          return;
        }
        phases[e.key] = null;
        phaseInfo[e.key] = null;
        taskProg[e.key] = null;
        const quiet = silent.delete(e.key) && e.state === 'done';
        if (e.key === 'setup') refreshPrereqs();
        if (e.state === 'done' && !quiet) toast('ok', e.message ?? 'Done.');
        if (e.state === 'error') toast('error', e.message ?? 'Something went wrong.');
        if (e.state === 'confirm_set_aside') {
          const g = ov?.games.find((x) => x.id === e.key);
          if (g) {
            rememberChoice = false;
            confirm = {
              title: 'Set aside official downloads?',
              body: (e.message ?? '') + ' If you also use this folder with the official launcher, it would download them again; the undo steps are written next to the game.',
              okLabel: 'Set aside and play',
              remember: 'Do this automatically next time',
              run: async (rem) => {
                if (rem) await saveSettings({ auto_set_aside: true });
                run(g, 'launch', { switch_revision: true });
              },
            };
          }
        }
        refresh();
      })
      .then((u) => unsub.push(u));

    refresh().then(backgroundChecks);
    // Launcher self-update (checked once per launch by the backend, like AzureCTL).
    // A downloaded update installs when the launcher closes, or now via Restart.
    api.onUpdate((s) => (upd = s)).then((u) => unsub.push(u));
    api.updateStatus().then((s) => (upd = s)).catch(() => {});
    refreshPrereqs().then(() => {
      // First launch on this PC, or a required tool is missing: start on Setup.
      const firstTime = load('setup-seen', '0') !== '1';
      if (firstTime || prereqs.some((p) => p.required && !p.ok)) view = 'setup';
      remember('setup-seen', '1');
    }).finally(() => (setupDecided = true));
    const poll = setInterval(refresh, 5000);
    const clock = setInterval(() => { if (Object.values(phaseInfo).some(Boolean)) now = Date.now(); }, 250);
    const checks = setInterval(backgroundChecks, CHECK_EVERY_MS);
    return () => {
      clearInterval(poll);
      clearInterval(clock);
      clearInterval(checks);
      unsub.forEach((u) => u());
    };
  });

  $effect(() => {
    if (showLog) tick().then(() => logEl?.scrollTo({ top: logEl.scrollHeight }));
  });
</script>

<svelte:window
  onpointerdown={(e) => {
    // Menus close on a click anywhere else.
    const t = e.target as HTMLElement | null;
    if (!t?.closest("[data-whatsnew]")) whatsNewOpen = false;
    if (t?.closest(".save-menu, .save-anchor, [data-menu-toggle]")) return;
    saveMenu = false;
    clientMenu = false;
  }}
  onkeydown={(e) => { if (e.key === "Escape") { saveMenu = false; clientMenu = false; whatsNewOpen = false; } }}
/>

<div class="app liquid-glass-backdrop" data-game={selected}>
  {#key `${selected}:${artKey}:${game?.repo_status.installed ?? false}`}
    <Backdrop game={selected} enabled={showArt} alive={artAlive} bind:current={artName} />
  {/key}
  <!-- title bar -->
  <header class="titlebar" data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      {#if ov && game && view === 'game'}
        {@const hs = status(game)}
        <span class="status-dot {hs.tone}" role="status" aria-label={hs.text} title={hs.text}>
          <span class="status-dot-label">{hs.text}</span>
        </span>
        <span class="status-dot muted" aria-hidden="true"></span>
      {/if}
      Kaysan Launcher
    </div>
    <nav class="topnav liquid-glass" use:glass aria-label="Games">
      {#each ov?.games ?? [] as g (g.id)}
        <button
          class="tab"
          class:active={view === 'game' && selected === g.id}
          data-game={g.id}
          onclick={() => select(g.id)}
          title={g.title}
        >
          <span class="tab-icon">
            <img src={g.id === 'azurepro' ? azIcon : ksIcon} alt="" draggable="false" />
            {#if g.busy}<span class="dot busy"></span>
            {:else if g.running}<span class="dot ok"></span>
            {:else if g.repo_status.behind > 0}<span class="dot info"></span>{/if}
          </span>
          <span class="tab-label">{g.title}</span>
        </button>
      {/each}
      <span class="topnav-sep" aria-hidden="true"></span>
      <button class="nav-btn" class:active={view === 'setup'} onclick={() => (view = 'setup')} aria-label="Setup" title="Setup">
        <svg viewBox="0 0 24 24"><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.5 2.5-2.4-.6-.6-2.4z" /></svg>
        {#if missingRequired.length}<span class="dot warn"></span>{/if}
      </button>
      <button class="nav-btn" class:active={view === 'settings'} onclick={() => (view = 'settings')} aria-label="Settings" title="Settings">
        <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" /></svg>
      </button>
    </nav>
    <div class="title-right">
    <div class="win-controls">
      <button class="win-btn" aria-label="Minimize" onclick={() => win?.minimize()}>
        <svg viewBox="0 0 12 12"><path d="M2 6h8" /></svg>
      </button>
      <button class="win-btn" aria-label="Maximize" onclick={() => win?.toggleMaximize()}>
        <svg viewBox="0 0 12 12"><rect x="2.5" y="2.5" width="7" height="7" rx="1.5" /></svg>
      </button>
      <button class="win-btn close" aria-label="Close" onclick={() => win?.close()}>
        <svg viewBox="0 0 12 12"><path d="M3 3l6 6M9 3l-6 6" /></svg>
      </button>
    </div>
    </div>
  </header>

  {#if upd.phase === 'installing'}
    <div class="liquid-glass-scrim updating" role="alert">
      <div class="modal liquid-glass liquid-glass--modal" use:glass={{ blurRadius: 9 }}>
        <h2><span class="spinner"></span> Updating Kaysan Launcher</h2>
        <p>Installing {upd.version}. The launcher restarts by itself in a moment.</p>
      </div>
    </div>
  {/if}

  <div class="body">

    <main class="main">
      {#if !ov}
        <div class="loading">Loading…</div>
      {:else if !ov.settings.root_chosen}
        <!-- first startup -->
        <section class="first-run">
          <div class="panel liquid-glass first-run-card" use:glass={{ blurRadius: 9 }}>
            <h1>Welcome to Kaysan Launcher</h1>
            <p class="setting-desc">Choose where the server files go. Each game gets its own folder inside it, with its saves and builds. You can move it later in Settings.</p>
            <div class="first-run-path">
              <svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>
              <span class="path">{firstRunPath ?? ov.settings.default_root}</span>
            </div>
            <div class="row gap end">
              <button class="btn ghost" onclick={pickFirstRun}>Choose another folder…</button>
              <button class="btn" onclick={confirmFirstRun}>{firstRunPath ? 'Use this folder' : 'Use the default'}</button>
            </div>
          </div>
        </section>
      {:else if view === 'setup'}
        <!-- setup -->
        <section class="page setup-page">
          <h1>Setup</h1>
          <p class="lead">
            The servers are built from source on this PC, so a few free tools are needed.
            {#if ov.settings.platform === 'linux'}
              Install missing tools with your distribution's package manager. For Play, use a 64-bit Wine/Lutris prefix and choose the Windows game folder inside its <span class="mono">drive_c</span>.
            {:else}
              Each missing tool can be installed here.
            {/if}
          </p>
          <div class="prereq-list liquid-glass" use:glass={{ blurRadius: 9 }}>
            {#each prereqs as p (p.id)}
              <div class="prereq">
                <span class="check" class:ok={p.ok} class:opt={!p.required && !p.ok}>
                  {#if p.ok}<svg viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>{:else}<svg viewBox="0 0 24 24"><path d="M12 7v6M12 16.5v.5" /></svg>{/if}
                </span>
                <div class="prereq-text">
                  <div class="prereq-name">{p.name} {#if !p.required}<span class="chip-sm">optional</span>{/if}</div>
                  <div class="prereq-purpose">{p.problem ?? p.purpose}{p.ok && p.found ? ` · ${p.found}` : ''}</div>
                </div>
                {#if !p.ok}
                  <button class="btn" disabled={!!ov.setupBusy} onclick={() => api.installPrereq(p.id).catch((e) => toast('error', String(e)))}>
                    {ov.setupBusy === `Installing ${p.id}` ? 'Installing…' : ov.settings.platform === 'linux' ? 'Instructions' : 'Install'}
                  </button>
                {/if}
              </div>
            {/each}
          </div>
          <p class="lead companion-lead">Optional companion apps. Each is a single EXE that updates itself; both are also under Settings.</p>
          <div class="prereq-list liquid-glass" use:glass={{ blurRadius: 9 }}>
            {#each COMPANIONS as c (c.name)}
              <div class="prereq">
                <span class="check opt">
                  <svg viewBox="0 0 24 24"><path d="M12 5v10M7.5 11l4.5 4.5 4.5-4.5M6 19h12" /></svg>
                </span>
                <div class="prereq-text">
                  <div class="prereq-name">{c.name} <span class="chip-sm">optional</span></div>
                  <div class="prereq-purpose">{c.purpose}</div>
                </div>
                <button class="btn ghost" onclick={() => openDownload(c.url)}>Download</button>
              </div>
            {/each}
          </div>
          {#if ov.setupBusy}
            <div class="setup-progress"><span class="spinner"></span>{phases['setup'] ?? ov.setupBusy}</div>
          {/if}
          <div class="row gap setup-actions">
            <button class="btn ghost" onclick={refreshPrereqs}>Check again</button>
            {#if !missingRequired.length}<button class="btn" onclick={() => (view = 'game')}>Continue</button>{/if}
          </div>
          {#if (logs['setup'] ?? []).length}
            <pre class="mini-log liquid-glass-menu">{(logs['setup'] ?? []).slice(-12).join('\n')}</pre>
          {/if}
        </section>
      {:else if view === 'settings'}
        <!-- settings -->
        <section class="settings-page">
          <header class="page-head">
            <h1>Settings</h1>
            <span class="liquid-glass-chip status muted">Kaysan Launcher {ov.settings.version}</span>
          </header>

          <div class="settings-grid">
            <div class="panel liquid-glass" use:glass={{ blurRadius: 9 }}>
              <h2 class="panel-title">Updates</h2>
              <label class="setting">
                <div>
                  <div class="setting-name">Update automatically</div>
                  <div class="setting-desc">Pull the latest server changes from GitLab and rebuild before you play.</div>
                </div>
                <input type="checkbox" class="switch" checked={ov.settings.auto_update} onchange={(e) => saveSettings({ auto_update: e.currentTarget.checked })} />
              </label>
              <label class="setting">
                <div>
                  <div class="setting-name">Set aside official downloads</div>
                  <div class="setting-desc">Azurepro: rename resources the official launcher downloaded without asking. Nothing is deleted.</div>
                </div>
                <input type="checkbox" class="switch" checked={ov.settings.auto_set_aside} onchange={(e) => saveSettings({ auto_set_aside: e.currentTarget.checked })} />
              </label>
            </div>

            <div class="panel liquid-glass" use:glass={{ blurRadius: 9 }}>
              <h2 class="panel-title">Appearance</h2>
              <div class="setting">
                <div>
                  <div class="setting-name">Theme</div>
                  <div class="setting-desc">Dark suits the glass best.</div>
                </div>
                <div class="segmented">
                  <button class:on={theme === 'dark'} onclick={() => setTheme('dark')}>Dark</button>
                  <button class:on={theme === 'light'} onclick={() => setTheme('light')}>Light</button>
                </div>
              </div>
              <label class="setting">
                <div>
                  <div class="setting-name">Character art backgrounds</div>
                  <div class="setting-desc">Show artwork behind the glass. Pick which ones below.</div>
                </div>
                <input type="checkbox" class="switch" checked={showArt} onchange={(e) => { showArt = e.currentTarget.checked; remember('art', showArt ? '1' : '0'); }} />
              </label>
              <div class="setting">
                <div>
                  <div class="setting-name">Game info layout</div>
                  <div class="setting-desc">Where the server version and game folder show.</div>
                </div>
                <div class="segmented">
                  {#each [["cards", "Cards"], ["line", "Line"], ["bar", "Bar"], ["drawer", "Drawer"], ["hover", "Hover"]] as [id, label] (id)}
                    <button class:on={layout === id} onclick={() => setLayout(id as InfoLayout)}>{label}</button>
                  {/each}
                </div>
              </div>
              <label class="setting">
                <div>
                  <div class="setting-name">Living background</div>
                  <div class="setting-desc">The artwork slowly drifts and zooms. Uses more CPU and GPU while the launcher is open.</div>
                </div>
                <input type="checkbox" class="switch" checked={artAlive} onchange={(e) => { artAlive = e.currentTarget.checked; remember('art-alive', artAlive ? '1' : '0'); }} />
              </label>
              <label class="setting">
                <div>
                  <div class="setting-name">Artwork caption</div>
                  <div class="setting-desc">Name the character in the corner.</div>
                </div>
                <input type="checkbox" class="switch" checked={caption} onchange={(e) => { caption = e.currentTarget.checked; remember("art-caption", caption ? "1" : "0"); }} />
              </label>
              <div class="setting">
                <div>
                  <div class="setting-name">Change artwork every</div>
                  <div class="setting-desc">Off keeps one image until you switch games.</div>
                </div>
                <div class="segmented">
                  {#each [[12, '12s'], [24, '24s'], [60, '1m'], [0, 'Off']] as [secs, label] (secs)}
                    <button class:on={artPrefs.interval === secs} onclick={() => setArtInterval(secs as number)}>{label}</button>
                  {/each}
                </div>
              </div>
            </div>

            <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
              <h2 class="panel-title">Storage</h2>
              <div class="setting">
                <div class="grow">
                  <div class="setting-name">Server files</div>
                  <div class="setting-desc path">{ov.settings.install_root}</div>
                </div>
                <div class="row gap-sm">
                  <button class="btn ghost" onclick={() => openPath(ov!.settings.install_root).catch((e) => toast('error', String(e)))}>Open</button>
                  <button class="btn ghost" disabled={moving} onclick={moveInstallRoot}>{moving ? 'Moving…' : 'Move…'}</button>
                </div>
              </div>
              {#if moving}
                <div class="move-status">
                  <div class="activity-line"><span class="spinner"></span>{phases['move'] ?? 'Moving server files'}</div>
                  <div class="activity-tail mono">{(logs['move'] ?? []).at(-1) ?? ''}</div>
                  <div class="progress"><span></span></div>
                </div>
              {/if}
              {#if ov.settings.platform === 'windows'}
              <label class="setting">
                <div class="grow">
                  <div class="setting-name">Compress combat logs</div>
                  <div class="setting-desc">When you close the launcher, shrink kaysanrooms combat logs to about an eighth of their size. They stay where they are and open as usual. If the game is running, this waits until you close it.</div>
                  <div class="setting-desc setting-note">With a large backlog of logs, your drive may be busy for some time after closing.</div>
                </div>
                <input type="checkbox" class="switch" checked={ov.settings.compress_logs} onchange={(e) => saveSettings({ compress_logs: e.currentTarget.checked })} />
              </label>
              {/if}
            </div>

            {#each ov.games.filter((x) => x.slim) as g (g.id)}
              {@const s = g.slim!}
              {@const ready = !!s.production && !s.production_problem}
              <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
                <h2 class="panel-title">Slim game client <span class="chip-sm beta">Beta</span></h2>
                <div class="setting">
                  <div class="grow">
                    <div class="setting-name">Production game folder</div>
                    <div class="setting-desc" class:mono-path={!!s.production}>{s.production ?? 'Your normal Zenless Zone Zero install. Needed before the slim client can be turned on.'}</div>
                    {#if s.production_problem}<div class="setting-desc warn-text">{s.production_problem}</div>{/if}
                  </div>
                  <div class="row gap-sm">
                    <button class="btn ghost" disabled={!!g.busy || g.running} onclick={() => chooseProduction(g)}>{s.production ? 'Change…' : 'Choose…'}</button>
                  </div>
                </div>
                <label class="setting" class:off={!ready && !s.enabled}>
                  <div>
                    <div class="setting-name">Use a slim client for {g.title}</div>
                    <div class="setting-desc">Takes about 9 GiB instead of 75 by reading the files both games share from your production game, so keep that one installed. It's only read, never changed. Turning this on doesn't change your game folder yet.</div>
                  </div>
                  <input type="checkbox" class="switch" checked={s.enabled} disabled={(!ready && !s.enabled) || !!g.busy} onchange={(e) => setSlim(g, e.currentTarget)} />
                </label>
                {#if s.enabled && !s.active}
                  <div class="setting">
                    <div class="grow">
                      <div class="setting-name">{g.client_ok ? 'Slim my install' : 'Get the slim client'}</div>
                      <div class="setting-desc">{s.unavailable ?? (g.client_ok ? 'Makes a slim copy next to your current client and switches to it. Your current client stays until you delete it.' : "Downloads only what your production game doesn't have.")}</div>
                    </div>
                    <div class="row gap-sm">
                      <button class="btn" disabled={!!s.unavailable || !ready || !!g.busy || g.running} onclick={() => askSlim(g)}>{g.client_ok ? 'Slim my install…' : 'Get it…'}</button>
                    </div>
                  </div>
                {:else if s.active}
                  <div class="setting">
                    <div class="grow">
                      <div class="setting-name">Slim client in use</div>
                      <div class="setting-desc mono-path">{g.client_path}</div>
                    </div>
                    <div class="row gap-sm">
                      <button class="btn ghost" disabled={!ready || !!g.busy || g.running} onclick={() => runShown(g, 'client_slim_repair')}>Check and repair</button>
                    </div>
                  </div>
                  {#if s.full_client}
                    <div class="setting">
                      <div class="grow">
                        <div class="setting-name">Your full client is still here</div>
                        <div class="setting-desc mono-path">{s.full_client}</div>
                      </div>
                      <div class="row gap-sm">
                        <button class="btn ghost" disabled={!!g.busy || g.running} onclick={() => useFullAgain(g)}>Use it again</button>
                        <button class="btn danger" disabled={!ready || !!g.busy || g.running} onclick={() => askRemoveFull(g)}>Delete…</button>
                      </div>
                    </div>
                  {/if}
                {/if}
              </div>
            {/each}
            <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
              <h2 class="panel-title">Companion apps</h2>
              <div class="setting">
                <div class="grow">
                  <div class="setting-name">LiveMeter</div>
                  <div class="setting-desc">Damage meter and combat reports, plus editors for characters, Drive Discs and Deadly Assault zones. Updates itself.</div>
                </div>
                <div class="row gap-sm">
                  <button class="btn ghost" onclick={() => openDownload(LIVEMETER_URL)}>Get LiveMeter</button>
                </div>
              </div>
              <div class="setting">
                <div class="grow">
                  <div class="setting-name">AzureCTL</div>
                  <div class="setting-desc">Admin controls for the Azurepro server: characters, gear, Anima, Kibo and World Difficulty. Download AzureCTL.exe from GitHub and run it; it updates itself.</div>
                </div>
                <div class="row gap-sm">
                  <button class="btn ghost" onclick={() => openDownload(AZURECTL_URL)}>Get AzureCTL</button>
                </div>
              </div>
              <div class="setting">
                <div class="grow">
                  <div class="setting-name">Beta Runs on endgame.moe</div>
                  <div class="setting-desc">Browse and upload Deadly Assault and Shiyu Defense runs from the beta, filtered by team cost.</div>
                </div>
                <div class="row gap-sm">
                  <button class="btn ghost" onclick={() => openDownload(BETA_RUNS_URL)}>Open Beta Runs</button>
                </div>
              </div>
            </div>

            {#if ov.settings.platform === 'windows'}
            {#each ov.games.filter((x) => x.id === injGame) as g (g.id)}
              {@const hasXxmi = g.inject.some((d) => isXxmi(d.path))}
              <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
                <div class="gallery-head">
                  <h2 class="panel-title">Load DLLs into the game</h2>
                  <div class="segmented" role="tablist" aria-label="Game">
                    {#each ov.games as x (x.id)}
                      <button role="tab" aria-selected={injGame === x.id} class:on={injGame === x.id} onclick={() => (injGame = x.id)}>{x.title}</button>
                    {/each}
                  </div>
                </div>
                <div class="gallery-bar">
                  <span class="setting-desc">
                    For mod loaders such as XXMI. Each one is loaded into {g.title} as soon as it starts from Play. Changes apply the next time you press Play; the log shows what loaded.
                  </span>
                  <div class="row gap-sm">
                    {#if g.id === 'kaysanrooms' && !hasXxmi}
                      <button class="btn ghost sm" onclick={() => addXxmi(g)}>Add XXMI</button>
                    {/if}
                    <button class="btn ghost sm" onclick={() => addDll(g)}>Add DLL…</button>
                  </div>
                </div>
                {#each g.inject as d, i (d.path)}
                  <label class="setting">
                    <div class="grow">
                      <div class="setting-name">{isXxmi(d.path) ? 'XXMI (ZZMI)' : fileName(d.path)}</div>
                      <div class="setting-desc mono-path">{d.path}</div>
                    </div>
                    <div class="row gap-sm">
                      <button class="btn ghost sm" onclick={(e) => { e.preventDefault(); saveInject(g.id, g.inject.filter((_, j) => j !== i)); }}>Remove</button>
                      <input type="checkbox" class="switch" checked={d.enabled} onchange={(e) => saveInject(g.id, g.inject.map((x, j) => (j === i ? { ...x, enabled: e.currentTarget.checked } : x)))} />
                    </div>
                  </label>
                {:else}
                  <div class="setting"><div class="setting-desc">No DLLs added for {g.title}.</div></div>
                {/each}
              </div>
            {/each}

            {:else}
            <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
              <h2 class="panel-title">Wine game settings</h2>
              <div class="setting-desc">DLL injection is not available on Linux. Configure Wine DLL overrides in Lutris instead. The launcher uses the prefix inferred from the selected game folder.</div>
            </div>
            {/if}

            <div class="panel liquid-glass span-2" use:glass={{ blurRadius: 9 }}>
              <div class="gallery-head">
                <h2 class="panel-title">Backgrounds</h2>
                <div class="segmented" role="tablist" aria-label="Game">
                  {#each ov.games as g (g.id)}
                    <button role="tab" aria-selected={artGame === g.id} class:on={artGame === g.id} onclick={() => (artGame = g.id)}>{g.title}</button>
                  {/each}
                </div>
              </div>
              <div class="gallery-bar">
                <span class="setting-desc">
                  {#if galleryArt.length}
                    {galleryArt.filter((a) => isShown(artGame, a.path)).length} of {galleryArt.length} shown. Click an image to show or hide it.
                  {:else}
                    No artwork yet. Add PNG, JPG or WebP images to this game's art folder.
                  {/if}
                </span>
                <div class="row gap-sm">
                  {#if galleryArt.length}
                    <button class="btn ghost sm" onclick={() => setAll(artGame, galleryArt.map((a) => a.path), true)}>Show all</button>
                    <button class="btn ghost sm" onclick={() => setAll(artGame, galleryArt.map((a) => a.path), false)}>Hide all</button>
                  {/if}
                  <button class="btn ghost sm" onclick={() => api.artworkFolder(artGame).then(openPath).then(() => { artKey++; galleryKey++; }).catch((e) => toast('error', String(e)))}>Open folder</button>
                </div>
              </div>
              {#if galleryArt.length}
                <div class="gallery">
                  {#each galleryArt as a (a.path)}
                    {@const on = isShown(artGame, a.path)}
                    <button class="thumb" class:off={!on} aria-pressed={on} title={a.name} onclick={() => setShown(artGame, a.path, !on)}>
                      <img src={artSrc(a.path)} alt="" loading="lazy" decoding="async" draggable="false" />
                      <span class="thumb-name">{a.name}</span>
                      <span class="thumb-check" aria-hidden="true">
                        {#if on}<svg viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>{/if}
                      </span>
                    </button>
                  {/each}
                </div>
              {/if}
            </div>
          </div>
        </section>
      {:else if game}
        {@const g = game}
        {@const p = primary(g)}
        <!-- game -->
        <section class="hero">
          <div class="hero-top">
            <div>
              <h1 class="title">{g.title}</h1>
              <div class="subtitle-row">
                {#if layout === 'line' && g.changes.length}
                  {@const fresh = g.changes.filter((c) => c.incoming).length}
                  <div class="whatsnew-anchor">
                    <button class="star-btn" class:on={whatsNewOpen} data-whatsnew title={fresh ? `What's new · ${fresh} new` : "What's new"} aria-label="What's new" aria-expanded={whatsNewOpen} onclick={() => (whatsNewOpen = !whatsNewOpen)}>
                      <svg viewBox="0 0 24 24"><path d="M12 3l2.2 5.6L20 9l-4.6 3.8L17 19l-5-3.2L7 19l1.6-6.2L4 9l5.8-.4z" /></svg>
                      {#if fresh}<span class="dot info"></span>{/if}
                    </button>
                    {#if whatsNewOpen}
                      <div class="whatsnew liquid-glass-menu" role="dialog" aria-label="What's new" data-whatsnew>
                        <div class="card-label">What's new</div>
                        <ul class="changes-list">
                          {#each g.changes as c (c.hash)}
                            <li class:incoming={c.incoming}>
                              <span class="change-dot"></span>
                              <span class="change-subject" title={c.subject}>{c.subject}</span>
                              {#if c.incoming}<span class="change-tag">New</span>{/if}
                              <span class="change-date">{ago(c.date)}</span>
                            </li>
                          {/each}
                        </ul>
                      </div>
                    {/if}
                  </div>
                {/if}
                <p class="subtitle">{g.subtitle}</p>
              </div>
            </div>
          </div>

          {#if g.branches.length > 1}
            <div class="branch-row">
              <div class="segmented big" role="radiogroup" aria-label="Branch">
                {#each g.branches as b (b.name)}
                  <button role="radio" aria-checked={g.branch === b.name} class:on={g.branch === b.name} disabled={!!g.busy || g.running} onclick={() => switchBranch(g, b.name)}>
                    {b.label}
                  </button>
                {/each}
              </div>
            </div>
          {/if}

          {#if layout === 'line'}
            <!-- 1: one line of chips under the title -->
            <div class="info-line" use:longestFirst>
              {#if g.repo_status.installed}
                <span class="info-chip" title={g.repo_status.head_subject ?? ''}>
                  <svg viewBox="0 0 24 24"><circle cx="6" cy="6" r="2" /><circle cx="6" cy="18" r="2" /><circle cx="18" cy="8" r="2" /><path d="M6 8v8M18 10c0 4-6 3-10 6" /></svg>
                  {g.branches.find((b) => b.name === g.branch)?.label} · <span class="mono">{g.repo_status.head}</span> · {ago(g.repo_status.head_date)}
                </span>
              {:else}
                <span class="info-chip muted-chip">Not installed</span>
              {/if}
              {#if g.client_ok && !oneClientChip(g)}
                <!-- No client menu here, so the folder gets its own chip; just its name, the full path on hover. -->
                <button class="info-chip" title={g.client_path ?? ''} onclick={() => chooseClient(g)}>
                  <svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>
                  <span class="chip-path">{folderName(g.client_path)}</span><span class="chip-action">Change</span>
                </button>
              {:else if !g.client_ok}
                <button class="info-chip action-chip" onclick={() => chooseClient(g)}>
                  <svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>
                  Choose game folder
                </button>
              {/if}
              {#if g.client_update && !clientOutdated(g)}
                {@const cu = g.client_update}
                <!-- Version and game folder in one chip: the version opens the client menu (which shows
                     the full path), Change picks another folder. -->
                <span class="info-chip split-chip" class:on={clientMenu}>
                <button class="chip-part" data-menu-toggle title={g.client_path ? `Game client · ${g.client_path}` : 'Game client'} onclick={(e) => toggleClientMenu(e.currentTarget.parentElement ?? e.currentTarget)}>
                  {#if g.client_ok && cu.state === 'current'}
                    <!-- up to date -->
                    <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M8 12.5l2.7 2.7L16 9.8" /></svg>
                  {:else if !g.client_ok}
                    <svg viewBox="0 0 24 24"><path d="M12 3v12M7 10l5 5 5-5M5 21h14" /></svg>
                  {:else}
                    <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 8v5M12 16v.01" /></svg>
                  {/if}
                  {#if !g.client_ok}Get the game
                  {:else if cu.version}{g.slim?.active ? 'Slim client' : 'Client'} {cu.version}{cu.preload?.ready ? ` · ${cu.preload.version} preloaded` : ''}
                  {:else}Client version unknown{/if}
                </button>
                {#if g.client_ok}
                  <button class="chip-part chip-action" title={`Use a different game folder (now ${g.client_path})`} onclick={() => { clientMenu = false; chooseClient(g); }}>Change</button>
                {/if}
                </span>
              {/if}
              {#if g.id === 'kaysanrooms'}
                <button class="info-chip" title="Deadly Assault and Shiyu Defense runs from the beta, on endgame.moe" onclick={() => openDownload(BETA_RUNS_URL)}>
                  <svg viewBox="0 0 24 24"><path d="M8 21h8M12 17v4M7 4h10v5a5 5 0 0 1-10 0zM7 6H4v1a3 3 0 0 0 3 3M17 6h3v1a3 3 0 0 1-3 3" /></svg>
                  Beta Runs<span class="chip-action">endgame.moe</span>
                </button>
              {/if}
            </div>
          {:else if layout === 'hover' || layout === 'cards'}
            <!-- 4: full details, revealed when the pointer is near the top-left -->
            <div class="hover-zone" class:static-cards={layout === 'cards'}>
              <div class="hover-hint">Details</div>
              <div class="hover-details">
              <div class="cards">
                <div class="card liquid-glass" use:glass={{ blurRadius: 9 }}>
                  <div class="card-label">Server version</div>
                  {#if g.repo_status.installed}
                    <div class="card-value mono">{g.repo_status.head} <span class="muted">· {g.branches.find((b) => b.name === g.branch)?.label}</span></div>
                    <div class="card-sub" title={g.repo_status.head_subject ?? ''}>{g.repo_status.head_subject}</div>
                    <div class="card-foot">
                      Updated {ago(g.repo_status.head_date)}
                      {#if g.last_checked} · checked {ago(g.last_checked)}{/if}
                    </div>
                  {:else}
                    <div class="card-value">Not downloaded</div>
                    <div class="card-sub">Install downloads it from GitLab and builds it.</div>
                  {/if}
                </div>
    
                <div class="card liquid-glass" use:glass={{ blurRadius: 9 }}>
                  <div class="card-label">Game folder</div>
                  {#if g.client_path}
                    <div class="card-value path" title={g.client_path}>{g.client_path}</div>
                    <div class="card-sub">{g.client_ok ? (g.client_update?.version ? `Client ${g.client_update.version}${g.client_update.state === 'patch' || g.client_update.state === 'full' ? ` · update to ${g.client_update.required}` : ''}` : 'Found ' + g.client_marker) : g.client_marker + ' is missing here'}</div>
                  {:else}
                    <div class="card-value">Not set</div>
                    <div class="card-sub">{g.client_hint}.</div>
                  {/if}
                  <div class="card-foot">
                    <button class="link" onclick={() => chooseClient(g)}>{g.client_path ? 'Change' : 'Choose folder'}</button>
                    {#if g.client_path}<button class="link" onclick={() => openPath(g.client_path!).catch((e) => toast('error', String(e)))}>Open</button>{/if}
                    {#if g.client_update}<button class="link" data-menu-toggle onclick={(e) => toggleClientMenu(e.currentTarget)}>Game client</button>{/if}
                  </div>
                </div>
              </div>
    
              {#if g.changes.length}
                <div class="changes liquid-glass" use:glass={{ blurRadius: 9 }}>
                  <div class="card-label">What's new</div>
                  <ul>
                    {#each g.changes as c (c.hash)}
                      <li class:incoming={c.incoming}>
                        <span class="change-dot"></span>
                        <span class="change-subject" title={c.subject}>{c.subject}</span>
                        {#if c.incoming}<span class="change-tag">New</span>{/if}
                        <span class="change-date">{ago(c.date)}</span>
                      </li>
                    {/each}
                  </ul>
                </div>
              {/if}
    
              </div>
            </div>
          {/if}
        </section>

        <!-- action bar -->
        <section class="actionbar liquid-glass" use:glass={{ blurRadius: 9 }}>
          <div class="activity">
            {#if g.busy}
              {@const pct = progress(g)}
              <div class="activity-line"><span class="spinner"></span>{phases[g.id] ?? g.busy}{#if pct !== null}<span class="pct">{pct}%</span>{/if}</div>
              {#if taskProg[g.id]?.detail || cancellable(phaseInfo[g.id]?.phase)}
                <div class="activity-tail mono">{taskProg[g.id]?.detail ?? ''}{#if cancellable(phaseInfo[g.id]?.phase)}{taskProg[g.id]?.detail ? ' · ' : ''}<button class="link inline" onclick={() => api.cancelTask(g.id)}>Cancel</button>{/if}</div>
              {:else}
                <div class="activity-tail mono">{(logs[g.id] ?? []).at(-1) ?? ''}</div>
              {/if}
              {#if pct !== null}
                <div class="progress determinate" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct}><span style="width: {pct}%"></span></div>
              {:else}
                <div class="progress"><span></span></div>
              {/if}
            {:else if g.preloading}
              <!-- downloads in the background; Play stays available -->
              {@const prog = taskProg[preloadKey(g)]}
              <div class="activity-line"><span class="spinner"></span>Preloading {g.client_update?.preload?.version ?? 'the next version'}{#if prog}<span class="pct">{Math.floor(prog.pct)}%</span>{/if}</div>
              <div class="activity-tail mono">{prog?.detail ? `${prog.detail} · ` : ''}<button class="link inline" onclick={() => api.cancelTask(preloadKey(g))}>Cancel</button></div>
              <div class="progress" class:determinate={!!prog}><span style={prog ? `width: ${prog.pct}%` : ''}></span></div>
            {:else if g.running}
              <div class="activity-line">Playing. The servers stop when you close the game.</div>
            {:else if g.repo_status.dirty}
              <div class="activity-line warn-text">Server files don't match GitLab, so updates are paused.</div>
              <button class="link" onclick={() => askRepair(g)}>Repair</button>
            {:else if clientOutdated(g)}
              <!-- the client in the game folder is older than the server needs -->
              {@const cu = g.client_update!}
              <button class="client-notice" class:on={clientMenu} data-menu-toggle title="More options" onclick={(e) => toggleClientMenu(e.currentTarget)}>
                {#if cu.state === 'patch'}
                  <span class="activity-line">{cu.downloaded ? `The ${cu.steps.join(', ')} update is ready to install.` : `A ${cu.steps.join(', ')} update is available (${gib(cu.patch_bytes)}).`}</span>
                  <span class="activity-tail">Click <b>Update client</b> to {cu.downloaded ? 'apply' : 'download and apply'} it.</span>
                {:else}
                  <span class="activity-line">Your client is {cu.version}; the server needs {cu.required}.</span>
                  <span class="activity-tail">There's no update from {cu.version}. Click <b>Install new client</b>.</span>
                {/if}
              </button>
            {:else if upd.phase === 'ready'}
              <!-- launcher update, shown where the status goes -->
              <button
                class="update-pill liquid-glass-chip ready"
                title="{upd.version} installs when you close the launcher, or restart now."
                disabled={anyBusy}
                onclick={restartForUpdate}
              >
                {anyBusy ? `Update ${upd.version} downloaded · installs when you close` : upd.text}
              </button>
            {:else if upd.phase === 'downloading'}
              <span class="update-pill liquid-glass-chip"><span class="spinner"></span> {upd.text}</span>
            {:else if upd.phase === 'failed'}
              <button class="update-pill liquid-glass-chip" title="Details are in %LOCALAPPDATA%\KaysanLauncher\update-error.txt" onclick={() => api.updateCheck()}>{upd.text}</button>
            {:else if g.client_ok && g.client_update?.preload && !g.client_update.preload.ready}
              {@const next = g.client_update.preload}
              <button class="client-notice" onclick={() => preloadClient(g)}>
                <span class="activity-line">Preload {next.version} now ({gib(next.bytes)}).</span>
                <span class="activity-tail">It installs once the server moves. <b>Click to download</b>.</span>
              </button>
            {:else if layout === 'bar'}
              <div class="bar-info">
                <span title={g.repo_status.head_subject ?? ''}>{g.repo_status.installed ? `${g.branches.find((b) => b.name === g.branch)?.label} · ${g.repo_status.head}${g.repo_status.behind ? ` · ${g.repo_status.behind} update${g.repo_status.behind === 1 ? '' : 's'}` : ''}` : 'Not installed'}</span>
                <span class="bar-sep"></span>
                <button class="link-plain" title={g.client_path ?? ''} onclick={() => chooseClient(g)}>{g.client_ok ? g.client_path : 'Choose game folder'}</button>
              </div>
            {:else}
              <div class="activity-line muted">Ready.</div>
            {/if}
          </div>

          <div class="tools">
            <button class="icon-btn" title="Check for updates (launcher and server)" aria-label="Check for updates" disabled={!!g.busy} onclick={() => checkAll(g)}>
              <svg viewBox="0 0 24 24"><path d="M20 11a8 8 0 0 0-14.6-4.5M4 4v4h4M4 13a8 8 0 0 0 14.6 4.5M20 20v-4h-4" /></svg>
            </button>
            <button class="icon-btn" title="Rebuild" aria-label="Rebuild" disabled={!g.repo_status.installed || !!g.busy || g.running} onclick={() => run(g, 'build')}>
              <svg viewBox="0 0 24 24"><path d="M3 21h18M6 17V9l6-5 6 5v8M10 17v-4h4v4" /></svg>
            </button>
            <button class="icon-btn" title="Stop servers" aria-label="Stop servers" disabled={!g.repo_status.installed || !!g.busy} onclick={() => run(g, 'stop')}>
              <svg viewBox="0 0 24 24"><rect x="6" y="6" width="12" height="12" rx="2" /></svg>
            </button>
            <button class="icon-btn" title="Open server folder" aria-label="Open server folder" disabled={!g.repo_status.installed} onclick={() => openPath(g.path).catch((e) => toast('error', String(e)))}>
              <svg viewBox="0 0 24 24"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" /></svg>
            </button>
            {#if layout === 'drawer'}
              <button class="icon-btn" class:on={drawerOpen} title="Details" aria-label="Details" onclick={() => (drawerOpen = !drawerOpen)}>
                <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" /><path d="M12 11v5M12 8v.01" /></svg>
              </button>
            {/if}
            <button class="icon-btn" class:on={showLog} title="Show log" aria-label="Show log" onclick={() => (showLog = !showLog)}>
              <svg viewBox="0 0 24 24"><path d="M4 6h16M4 12h16M4 18h10" /></svg>
            </button>
            <div class="save-anchor">
              <button class="icon-btn" class:on={saveMenu} title="TC standard save" aria-label="TC standard save" disabled={!g.repo_status.installed} onclick={(e) => toggleSaveMenu(e.currentTarget)}>
                <svg viewBox="0 0 24 24"><path d="M5 4h11l3 3v13H5z" /><path d="M8 4v5h7V4M8 20v-6h8v6" /></svg>
                {#if g.save.tc_active || g.save.tc_outdated}<span class="dot info"></span>{/if}
              </button>
            </div>
            {#if g.repo_status.installed}
              <button class="icon-btn" title="Repair" aria-label="Repair" disabled={!!g.busy || g.running} onclick={() => askRepair(g)}>
                <svg viewBox="0 0 24 24"><path d="M12 3l8 4v5c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V7z" /></svg>
              </button>
            {/if}
          </div>

          {#if p.alt}
            <!-- two choices for an outdated client: patch this folder, or a fresh client -->
            <div class="play play-split liquid-glass" use:glass>
              <button class="split-half" onclick={p.act}>{p.label}</button>
              <span class="split-divider" aria-hidden="true"></span>
              <button class="split-half" onclick={p.alt.act}>{p.alt.label}</button>
            </div>
          {:else}
            <button class="play liquid-glass" use:glass class:busy={p.busy} disabled={p.busy || p.disabled} onclick={p.act}>
              {#if p.busy}<span class="spinner light"></span>{/if}
              <span class="play-label">{p.busy ? 'Working…' : p.label}</span>
            </button>
          {/if}
        </section>

        {#if saveMenu}
          <div class="save-menu liquid-glass-menu" role="menu" style="left: {menuPos.x}px; bottom: {menuPos.y}px">
            <div class="card-label">TC standard save</div>
            <p class="save-state">
              {#if !g.save.exists}No save yet. Launch the game and log in once first.
              {:else if g.save.tc_active}The TC standard save is in use.
              {:else if g.save.tc_outdated}An older TC standard save is in use.
              {:else}Your own save is in use.{/if}
            </p>
            <button class="menu-item" role="menuitem" disabled={!g.save.exists || g.save.tc_active || !!g.busy || g.running} onclick={() => askTcSwap(g)}>
              {g.save.tc_outdated ? 'Update TC standard save' : 'Use TC standard save'}
            </button>
            <button class="menu-item" role="menuitem" disabled={!g.save.latest_backup || !!g.busy || g.running} onclick={() => askTcRestore(g)}>
              Swap back to my save
            </button>
            {#if g.running}<p class="save-note">Close the game first.</p>{/if}
          </div>
        {/if}

        {#if clientMenu && g.client_update}
          {@const cu = g.client_update}
          <div class="save-menu client-menu liquid-glass-menu" role="menu" style="left: {clientMenuPos.x}px; {clientMenuPos.top !== undefined ? `top: ${clientMenuPos.top}px` : `bottom: ${clientMenuPos.bottom}px`}">
            <div class="card-label">Game client</div>
            {#if g.client_path}<p class="client-path mono" title={g.client_path}>{g.client_path}</p>{/if}
            <p class="save-state">
              {#if !g.client_ok}No game folder chosen. The server needs the {cu.required} client.
              {:else if cu.state === 'slim'}Your slim client is {cu.version ?? 'unfinished'}. Play updates it to {cu.required}.
              {:else if cu.state === 'current'}Your {g.slim?.active ? 'slim client' : 'client'} is {cu.version}, the version the server needs.
              {:else if cu.state === 'patch'}Your {g.slim?.active ? 'slim client' : 'client'} is {cu.version}. The server needs {cu.required}.
              {:else if cu.state === 'full'}Your client is {cu.version}. There's no patch from it to {cu.required}, so the full client is needed.
              {:else if cu.state === 'newer'}Your client is {cu.version}, newer than the {cu.required} the server supports.
              {:else}The client version couldn't be read from this folder.{/if}
            </p>
            {#if cu.state === 'patch'}
              <button class="menu-item" role="menuitem" disabled={!!g.busy || g.running} onclick={() => askClientUpdate(g)}>
                Update to {cu.required} <span class="menu-size">{gib(cu.patch_bytes)}</span>
              </button>
            {/if}
            {#if cu.preload}
              <button class="menu-item" role="menuitem" disabled={cu.preload.ready || g.preloading} onclick={() => preloadClient(g)}>
                {cu.preload.ready ? `${cu.preload.version} is preloaded` : g.preloading ? `Preloading ${cu.preload.version}…` : `Preload ${cu.preload.version}`} <span class="menu-size">{gib(cu.preload.bytes)}</span>
              </button>
              <p class="save-note">The server still needs {cu.required}. {cu.preload.version} installs when the server moves to it.</p>
            {/if}
            {#if g.slim?.active}
              <button class="menu-item" role="menuitem" disabled={!!g.busy || g.running || !g.slim.enabled} onclick={() => { clientMenu = false; run(g, 'client_slim_repair'); }}>
                Check and repair <span class="chip-sm beta">Beta</span>
              </button>
            {:else if g.slim?.enabled}
              <button class="menu-item" role="menuitem" disabled={!!g.busy || g.running || !!g.slim.unavailable || !!g.slim.production_problem} title={g.slim.unavailable ?? g.slim.production_problem ?? ''} onclick={() => askSlim(g)}>
                {g.client_ok ? 'Slim my install' : 'Get the slim client'} <span class="chip-sm beta">Beta</span>
              </button>
            {/if}
            {#if cu.full_bytes}
              <button class="menu-item" role="menuitem" disabled={!!g.busy || g.running} onclick={() => askFullClient(g)}>
                Download full {cu.full_version} client <span class="menu-size">{gib(cu.full_bytes)}</span>
              </button>
            {/if}
            <button class="menu-item" role="menuitem" onclick={() => { clientMenu = false; chooseClient(g); }}>
              {g.client_path ? 'Use a different game folder' : 'Choose game folder'}
            </button>
            {#if g.running}<p class="save-note">Close the game first.</p>{/if}
          </div>
        {/if}

        {#if layout === 'drawer' && drawerOpen}
          <!-- 3: details drawer -->
          <aside class="drawer liquid-glass" use:glass={{ blurRadius: 9 }} aria-label="Details">
            <div class="drawer-head"><span>Details</span><button class="link" onclick={() => (drawerOpen = false)}>Close</button></div>
            <div class="cards stacked">
              <div class="card liquid-glass" use:glass={{ blurRadius: 9 }}>
                <div class="card-label">Server version</div>
                {#if g.repo_status.installed}
                  <div class="card-value mono">{g.repo_status.head} <span class="muted">· {g.branches.find((b) => b.name === g.branch)?.label}</span></div>
                  <div class="card-sub" title={g.repo_status.head_subject ?? ''}>{g.repo_status.head_subject}</div>
                  <div class="card-foot">
                    Updated {ago(g.repo_status.head_date)}
                    {#if g.last_checked} · checked {ago(g.last_checked)}{/if}
                  </div>
                {:else}
                  <div class="card-value">Not downloaded</div>
                  <div class="card-sub">Install downloads it from GitLab and builds it.</div>
                {/if}
              </div>
  
              <div class="card liquid-glass" use:glass={{ blurRadius: 9 }}>
                <div class="card-label">Game folder</div>
                {#if g.client_path}
                  <div class="card-value path" title={g.client_path}>{g.client_path}</div>
                  <div class="card-sub">{g.client_ok ? 'Found ' + g.client_marker : g.client_marker + ' is missing here'}</div>
                {:else}
                  <div class="card-value">Not set</div>
                  <div class="card-sub">{g.client_hint}.</div>
                {/if}
                <div class="card-foot">
                  <button class="link" onclick={() => chooseClient(g)}>{g.client_path ? 'Change' : 'Choose folder'}</button>
                  {#if g.client_path}<button class="link" onclick={() => openPath(g.client_path!).catch((e) => toast('error', String(e)))}>Open</button>{/if}
                  {#if g.client_update}<button class="link" data-menu-toggle onclick={(e) => toggleClientMenu(e.currentTarget)}>Game client</button>{/if}
                </div>
              </div>
            </div>
  
            {#if g.changes.length}
              <div class="changes liquid-glass" use:glass={{ blurRadius: 9 }}>
                <div class="card-label">What's new</div>
                <ul>
                  {#each g.changes as c (c.hash)}
                    <li class:incoming={c.incoming}>
                      <span class="change-dot"></span>
                      <span class="change-subject" title={c.subject}>{c.subject}</span>
                      {#if c.incoming}<span class="change-tag">New</span>{/if}
                      <span class="change-date">{ago(c.date)}</span>
                    </li>
                  {/each}
                </ul>
              </div>
            {/if}
  
          </aside>
        {/if}

        {#if showLog}
          <section class="log liquid-glass-menu">
            <div class="log-head">
              <span>Log · {g.title}</span>
              <div class="row gap-sm">
                <button class="link" onclick={() => navigator.clipboard.writeText((logs[g.id] ?? []).join('\n')).then(() => toast('info', 'Log copied.'))}>Copy</button>
                <button class="link" onclick={() => (logs[g.id] = [])}>Clear</button>
                <button class="link" onclick={() => (showLog = false)}>Close</button>
              </div>
            </div>
            <pre bind:this={logEl}>{(logs[g.id] ?? []).join('\n') || 'Nothing yet.'}</pre>
          </section>
        {/if}
      {/if}
    </main>
  </div>

  {#if caption && artName && view === 'game'}
    <div class="art-caption" aria-hidden="true">{artName}</div>
  {/if}

  <!-- toasts -->
  <div class="toasts" aria-live="polite">
    {#each toasts as t (t.id)}
      <div class="toast liquid-glass-menu {t.kind}">{t.text}</div>
    {/each}
  </div>

  {#if showIntro && !confirm}
    <div class="liquid-glass-scrim" role="dialog" aria-modal="true" aria-labelledby="intro-title">
      <div class="modal intro liquid-glass liquid-glass--modal" use:glass={{ blurRadius: 9 }}>
        <h2 id="intro-title">Have you tried LiveMeter?</h2>
        <p>LiveMeter is a free companion app for kaysanrooms. It runs next to the game and lets you:</p>
        <ul>
          <li>See your team's damage live while you fight</li>
          <li>Open a full combat report after every battle</li>
          <li>Edit your characters, Drive Discs and Deadly Assault zones</li>
        </ul>
        <p class="intro-foot">It's optional and updates itself. You can always find it under Settings.</p>
        <div class="row gap end">
          <button class="btn ghost" onclick={() => closeIntro(false)}>Not now</button>
          <button class="btn" onclick={() => closeIntro(true)}>Get LiveMeter</button>
        </div>
      </div>
    </div>
  {/if}

  {#if showRunsIntro && !confirm}
    <div class="liquid-glass-scrim" role="dialog" aria-modal="true" aria-labelledby="runs-title">
      <div class="modal intro liquid-glass liquid-glass--modal" use:glass={{ blurRadius: 9 }}>
        <h2 id="runs-title">Upload your Deadly Assault runs</h2>
        <p>endgame.moe now has a Beta Runs archive. You can:</p>
        <ul>
          <li>Upload your Deadly Assault and Shiyu Defense runs</li>
          <li>See how other players cleared each phase and boss</li>
          <li>Filter runs by version, difficulty, team cost and agents</li>
        </ul>
        <p class="intro-foot">There's a Beta Runs button on the kaysanrooms page and in Settings.</p>
        <div class="row gap end">
          <button class="btn ghost" onclick={() => closeRunsIntro(false)}>Not now</button>
          <button class="btn" onclick={() => closeRunsIntro(true)}>Open Beta Runs</button>
        </div>
      </div>
    </div>
  {/if}

  {#if confirm}
    {@const c = confirm}
    <div class="liquid-glass-scrim" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <div class="modal liquid-glass liquid-glass--modal" use:glass={{ blurRadius: 9 }}>
        <h2 id="confirm-title">{c.title}</h2>
        <p>{c.body}</p>
        {#if c.remember}
          <label class="remember"><input type="checkbox" bind:checked={rememberChoice} /> {c.remember}</label>
        {/if}
        <div class="row gap end">
          <button class="btn ghost" onclick={() => (confirm = null)}>Cancel</button>
          {#if c.other}<button class="btn ghost" onclick={() => { const pick = c.other!.run; confirm = null; pick(); }}>{c.other.label}</button>{/if}
          <button class="btn" class:danger={c.danger} onclick={() => {
            // Take the action before closing: c follows confirm, so it's null afterwards.
            const action = c.run;
            const r = rememberChoice;
            confirm = null;
            action(r);
          }}>{c.okLabel}</button>
        </div>
      </div>
    </div>
  {/if}
</div>
