<script lang="ts">
  import '$lib/liquid-glass.css';
  import '$lib/app.css';
  import { onMount, tick } from 'svelte';
  import { open as pickFolder } from '@tauri-apps/plugin-dialog';
  import { openPath } from '@tauri-apps/plugin-opener';
  import { getCurrentWindow } from '@tauri-apps/api/window';
  import { glass } from '$lib/glass';
  import Backdrop from '$lib/Backdrop.svelte';
  import { api, type Overview, type GameStatus, type Prereq, type Action, type UpdateStatus } from '$lib/api';
  import { inTauri } from '$lib/mock';

  type View = 'game' | 'setup' | 'settings';
  type Toast = { id: number; kind: 'ok' | 'error' | 'info'; text: string };
  type Confirm = { title: string; body: string; okLabel: string; danger?: boolean; remember?: string; run: (remember: boolean) => void };

  const win = inTauri ? getCurrentWindow() : null;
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
  let artKey = $state(0); // bump to reload artwork (after install or adding images)
  let logEl = $state<HTMLElement | null>(null);
  let upd = $state<UpdateStatus>({ phase: 'idle', text: '', version: null, progress: 0 });
  async function restartForUpdate() {
    try { await api.updateRestart(); } catch (e) { toast('error', String(e)); }
  }
  let anyBusy = $derived(!!ov && (ov.games.some((g) => g.busy || g.running) || !!ov.setupBusy));
  let silent = new Set<string>(); // background update checks that shouldn't toast
  let toastId = 0;

  let game = $derived(ov?.games.find((g) => g.id === selected) ?? ov?.games[0] ?? null);
  let missingRequired = $derived(prereqs.filter((p) => p.required && !p.ok));

  function load(key: string, fallback: string) {
    try { return localStorage.getItem(key) ?? fallback; } catch { return fallback; }
  }
  function remember(key: string, value: string) {
    try { localStorage.setItem(key, value); } catch {}
  }

  async function refresh() {
    try { ov = await api.overview(); } catch (e) { toast('error', String(e)); }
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

  async function run(g: GameStatus, action: Action, opts?: { switch_revision?: boolean; branch?: string }) {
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
    if (!r.installed) return { label: 'Install', act: () => run(g, 'install') };
    if (!g.client_ok) return { label: 'Choose game folder', act: () => chooseClient(g) };
    const autoUpdate = ov?.settings.auto_update ?? true;
    if (autoUpdate && r.behind > 0 && !r.dirty && r.ahead === 0) return { label: 'Update & Play', act: () => run(g, 'launch') };
    if (g.needs_build) return { label: 'Build & Play', act: () => run(g, 'launch') };
    return { label: 'Play', act: () => run(g, 'launch') };
  }

  function status(g: GameStatus): { text: string; tone: 'ok' | 'warn' | 'info' | 'muted' } {
    const r = g.repo_status;
    if (!r.installed) return { text: 'Not installed', tone: 'muted' };
    if (g.running) return { text: 'Game running', tone: 'ok' };
    if (r.dirty || r.ahead > 0) return { text: 'Needs repair', tone: 'warn' };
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

  async function saveSettings(patch: Partial<{ auto_update: boolean; auto_set_aside: boolean; install_root: string | null }>) {
    if (!ov) return;
    const s = ov.settings;
    try {
      await api.saveSettings(patch.auto_update ?? s.auto_update, patch.auto_set_aside ?? s.auto_set_aside, patch.install_root ?? null);
      await refresh();
    } catch (e) {
      toast('error', String(e));
    }
  }

  async function moveInstallRoot() {
    const picked = await pickFolder({ directory: true, title: 'Where should the server files live?' });
    if (typeof picked === 'string') saveSettings({ install_root: picked });
  }

  function setTheme(t: 'light' | 'dark') {
    document.documentElement.dataset.theme = t;
    remember('theme', t);
  }

  onMount(() => {
    const unsub: (() => void)[] = [];
    api.onLog((e) => pushLog(e.key, e.line)).then((u) => unsub.push(u));
    api
      .onTask((e) => {
        if (e.state === 'running') {
          if (e.message) phases[e.key] = e.message;
          refresh();
          return;
        }
        phases[e.key] = null;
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
      if (prereqs.some((p) => p.required && !p.ok)) view = 'setup';
    });
    const poll = setInterval(refresh, 5000);
    const checks = setInterval(backgroundChecks, CHECK_EVERY_MS);
    return () => {
      clearInterval(poll);
      clearInterval(checks);
      unsub.forEach((u) => u());
    };
  });

  $effect(() => {
    if (showLog) tick().then(() => logEl?.scrollTo({ top: logEl.scrollHeight }));
  });
</script>

<div class="app liquid-glass-backdrop" data-game={selected}>
  {#key `${selected}:${artKey}:${game?.repo_status.installed ?? false}`}
    <Backdrop game={selected} enabled={showArt} />
  {/key}
  <!-- title bar -->
  <header class="titlebar" data-tauri-drag-region>
    <div class="brand" data-tauri-drag-region>
      <span class="brand-mark" aria-hidden="true"></span>
      Kaysan Launcher
    </div>
    <div class="title-right">
    {#if upd.phase === 'downloading'}
      <span class="update-pill liquid-glass-chip"><span class="spinner"></span> {upd.text}</span>
    {:else if upd.phase === 'ready'}
      <button
        class="update-pill liquid-glass-chip ready"
        title="{upd.version} installs when you close the launcher, or restart now."
        disabled={anyBusy}
        onclick={restartForUpdate}
      >
        {anyBusy ? `Update ${upd.version} downloaded · installs when you close` : upd.text}
      </button>
    {:else if upd.phase === 'failed'}
      <button class="update-pill liquid-glass-chip" title="Details are in %LOCALAPPDATA%\KaysanLauncher\update-error.txt" onclick={() => api.updateCheck()}>{upd.text}</button>
    {/if}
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
      <div class="modal liquid-glass liquid-glass--modal" use:glass>
        <h2><span class="spinner"></span> Updating Kaysan Launcher</h2>
        <p>Installing {upd.version}. The launcher restarts by itself in a moment.</p>
      </div>
    </div>
  {/if}

  <div class="body">
    <!-- rail -->
    <nav class="rail liquid-glass" use:glass aria-label="Games">
      {#each ov?.games ?? [] as g (g.id)}
        <button
          class="tile"
          class:active={view === 'game' && selected === g.id}
          data-game={g.id}
          onclick={() => select(g.id)}
          aria-label={g.title}
          title={g.title}
        >
          <span class="monogram">{g.id === 'azurepro' ? 'Az' : 'Ks'}</span>
          {#if g.busy}<span class="dot busy"></span>
          {:else if g.running}<span class="dot ok"></span>
          {:else if g.repo_status.behind > 0}<span class="dot info"></span>{/if}
        </button>
      {/each}
      <div class="rail-spacer"></div>
      <button class="rail-btn" class:active={view === 'setup'} onclick={() => (view = 'setup')} aria-label="Setup" title="Setup">
        <svg viewBox="0 0 24 24"><path d="M14.7 6.3a4 4 0 0 0-5.4 5.4L3 18l3 3 6.3-6.3a4 4 0 0 0 5.4-5.4l-2.5 2.5-2.4-.6-.6-2.4z" /></svg>
        {#if missingRequired.length}<span class="dot warn"></span>{/if}
      </button>
      <button class="rail-btn" class:active={view === 'settings'} onclick={() => (view = 'settings')} aria-label="Settings" title="Settings">
        <svg viewBox="0 0 24 24"><circle cx="12" cy="12" r="3" /><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z" /></svg>
      </button>
    </nav>

    <main class="main">
      {#if !ov}
        <div class="loading">Loading…</div>
      {:else if view === 'setup'}
        <!-- setup -->
        <section class="page">
          <h1>Setup</h1>
          <p class="lead">The servers are built from source on this PC, so a few free tools are needed. Each one installs with one click.</p>
          <div class="prereq-list liquid-glass" use:glass>
            {#each prereqs as p (p.id)}
              <div class="prereq">
                <span class="check" class:ok={p.ok} class:opt={!p.required && !p.ok}>
                  {#if p.ok}<svg viewBox="0 0 24 24"><path d="M5 12.5l4.5 4.5L19 7.5" /></svg>{:else}<svg viewBox="0 0 24 24"><path d="M12 7v6M12 16.5v.5" /></svg>{/if}
                </span>
                <div class="prereq-text">
                  <div class="prereq-name">{p.name} {#if !p.required}<span class="chip-sm">optional</span>{/if}</div>
                  <div class="prereq-purpose">{p.problem ?? p.purpose}{#if p.ok && p.found} · {p.found}{/if}</div>
                </div>
                {#if !p.ok}
                  <button class="btn" disabled={!!ov.setupBusy} onclick={() => api.installPrereq(p.id).catch((e) => toast('error', String(e)))}>
                    {ov.setupBusy === `Installing ${p.id}` ? 'Installing…' : 'Install'}
                  </button>
                {/if}
              </div>
            {/each}
          </div>
          {#if ov.setupBusy}
            <div class="setup-progress"><span class="spinner"></span>{phases['setup'] ?? ov.setupBusy}</div>
          {/if}
          <div class="row gap">
            <button class="btn ghost" onclick={refreshPrereqs}>Check again</button>
            {#if !missingRequired.length}<button class="btn" onclick={() => (view = 'game')}>Continue</button>{/if}
          </div>
          {#if (logs['setup'] ?? []).length}
            <pre class="mini-log liquid-glass-menu">{(logs['setup'] ?? []).slice(-12).join('\n')}</pre>
          {/if}
        </section>
      {:else if view === 'settings'}
        <!-- settings -->
        <section class="page">
          <h1>Settings</h1>
          <div class="settings liquid-glass" use:glass>
            <label class="setting">
              <div>
                <div class="setting-name">Update automatically</div>
                <div class="setting-desc">Pull the latest server changes from GitLab and rebuild before you play.</div>
              </div>
              <input type="checkbox" class="switch" checked={ov.settings.auto_update} onchange={(e) => saveSettings({ auto_update: e.currentTarget.checked })} />
            </label>
            <label class="setting">
              <div>
                <div class="setting-name">Azurepro: set aside official downloads without asking</div>
                <div class="setting-desc">Renames resources the official launcher downloaded so the private server can use the folder. Nothing is deleted.</div>
              </div>
              <input type="checkbox" class="switch" checked={ov.settings.auto_set_aside} onchange={(e) => saveSettings({ auto_set_aside: e.currentTarget.checked })} />
            </label>
            <div class="setting">
              <div>
                <div class="setting-name">Server files location</div>
                <div class="setting-desc path">{ov.settings.install_root}</div>
              </div>
              <div class="row gap-sm">
                <button class="btn ghost" onclick={() => openPath(ov!.settings.install_root).catch((e) => toast('error', String(e)))}>Open</button>
                <button class="btn ghost" onclick={moveInstallRoot}>Move…</button>
              </div>
            </div>
            <div class="setting">
              <div>
                <div class="setting-name">Appearance</div>
                <div class="setting-desc">Dark suits the glass best.</div>
              </div>
              <div class="segmented">
                <button class:on={document.documentElement.dataset.theme === 'dark'} onclick={() => setTheme('dark')}>Dark</button>
                <button class:on={document.documentElement.dataset.theme === 'light'} onclick={() => setTheme('light')}>Light</button>
              </div>
            </div>
            <label class="setting">
              <div>
                <div class="setting-name">Character art backgrounds</div>
                <div class="setting-desc">Azurepro shows the tuning art from its server files. Add your own images (like kaysanrooms mindscape art) to each game's art folder.</div>
              </div>
              <input type="checkbox" class="switch" checked={showArt} onchange={(e) => { showArt = e.currentTarget.checked; remember('art', showArt ? '1' : '0'); }} />
            </label>
            <div class="setting">
              <div>
                <div class="setting-name">Art folders</div>
                <div class="setting-desc">PNG, JPG or WebP. Wide images (about 2048×1130) look best.</div>
              </div>
              <div class="row gap-sm">
                {#each ov.games as g (g.id)}
                  <button class="btn ghost" onclick={() => api.artworkFolder(g.id).then(openPath).then(() => artKey++).catch((e) => toast('error', String(e)))}>{g.title}</button>
                {/each}
              </div>
            </div>
          </div>
          <p class="fine">Kaysan Launcher {ov.settings.version}</p>
        </section>
      {:else if game}
        {@const g = game}
        {@const p = primary(g)}
        {@const st = status(g)}
        <!-- game -->
        <section class="hero">
          <div class="hero-top">
            <div>
              <h1 class="title">{g.title}</h1>
              <p class="subtitle">{g.subtitle}</p>
            </div>
            <span class="liquid-glass-chip status {st.tone}">{st.text}</span>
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
              <span class="branch-note">{g.branches.find((b) => b.name === g.branch)?.note}</span>
            </div>
          {/if}

          <div class="cards">
            <div class="card liquid-glass" use:glass>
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
                <div class="card-sub">Install downloads it from GitLab and builds it. The first build takes several minutes.</div>
              {/if}
            </div>

            <div class="card liquid-glass" use:glass>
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
              </div>
            </div>
          </div>

          {#if g.changes.length}
            <div class="changes liquid-glass" use:glass>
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
        </section>

        <!-- action bar -->
        <section class="actionbar liquid-glass" use:glass>
          <div class="activity">
            {#if g.busy}
              <div class="activity-line"><span class="spinner"></span>{phases[g.id] ?? g.busy}</div>
              <div class="activity-tail mono">{(logs[g.id] ?? []).at(-1) ?? ''}</div>
              <div class="progress"><span></span></div>
            {:else if g.running}
              <div class="activity-line">Playing. The servers stop when you close the game.</div>
            {:else if g.repo_status.dirty || g.repo_status.ahead > 0}
              <div class="activity-line warn-text">Server files don't match GitLab, so updates are paused.</div>
              <button class="link" onclick={() => askRepair(g)}>Repair</button>
            {:else}
              <div class="activity-line muted">{(logs[g.id] ?? []).length ? 'Last: ' + ((logs[g.id] ?? []).at(-1) ?? '') : 'Ready.'}</div>
            {/if}
          </div>

          <div class="tools">
            <button class="icon-btn" title="Check for updates" aria-label="Check for updates" disabled={!g.repo_status.installed || !!g.busy} onclick={() => run(g, 'check')}>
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
            <button class="icon-btn" class:on={showLog} title="Show log" aria-label="Show log" onclick={() => (showLog = !showLog)}>
              <svg viewBox="0 0 24 24"><path d="M4 6h16M4 12h16M4 18h10" /></svg>
            </button>
            {#if g.repo_status.installed}
              <button class="icon-btn" title="Repair" aria-label="Repair" disabled={!!g.busy || g.running} onclick={() => askRepair(g)}>
                <svg viewBox="0 0 24 24"><path d="M12 3l8 4v5c0 4.5-3.4 8.3-8 9-4.6-.7-8-4.5-8-9V7z" /></svg>
              </button>
            {/if}
          </div>

          <button class="play liquid-glass" use:glass class:busy={p.busy} disabled={p.busy || p.disabled} onclick={p.act}>
            {#if p.busy}<span class="spinner light"></span>{/if}
            <span class="play-label">{p.busy ? 'Working…' : p.label}</span>
          </button>
        </section>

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

  <!-- toasts -->
  <div class="toasts" aria-live="polite">
    {#each toasts as t (t.id)}
      <div class="toast liquid-glass-menu {t.kind}">{t.text}</div>
    {/each}
  </div>

  {#if confirm}
    {@const c = confirm}
    <div class="liquid-glass-scrim" role="dialog" aria-modal="true" aria-labelledby="confirm-title">
      <div class="modal liquid-glass liquid-glass--modal" use:glass>
        <h2 id="confirm-title">{c.title}</h2>
        <p>{c.body}</p>
        {#if c.remember}
          <label class="remember"><input type="checkbox" bind:checked={rememberChoice} /> {c.remember}</label>
        {/if}
        <div class="row gap end">
          <button class="btn ghost" onclick={() => (confirm = null)}>Cancel</button>
          <button class="btn" class:danger={c.danger} onclick={() => { const r = rememberChoice; confirm = null; c.run(r); }}>{c.okLabel}</button>
        </div>
      </div>
    </div>
  {/if}
</div>
