// Launcher self-update from GitHub Releases (signed with the key in the release workflow).
//
// Policy: check at startup and every hour. If an update exists it downloads in the
// background. At startup, with nothing running, it installs straight away (the NSIS
// installer runs in passive mode and the launcher restarts). Otherwise the UI shows
// "Restart to update" so a build or a game session is never interrupted.
import { check, type Update } from '@tauri-apps/plugin-updater';
import { relaunch } from '@tauri-apps/plugin-process';
import { inTauri } from './mock';

export type UpdatePhase = 'idle' | 'downloading' | 'ready' | 'installing' | 'error';

export interface UpdateState {
  phase: UpdatePhase;
  version: string | null;
  notes: string | null;
  progress: number; // 0..1, while downloading
  error: string | null;
}

let pending: Update | null = null;
let busy = false;

export async function checkAndDownload(onState: (s: Partial<UpdateState>) => void): Promise<boolean> {
  if (!inTauri || busy || pending) return !!pending;
  busy = true;
  try {
    const update = await check();
    if (!update) return false;
    onState({ phase: 'downloading', version: update.version, notes: update.body ?? null, progress: 0, error: null });
    let total = 0;
    let got = 0;
    await update.download((e) => {
      if (e.event === 'Started') total = e.data.contentLength ?? 0;
      if (e.event === 'Progress') {
        got += e.data.chunkLength;
        if (total) onState({ progress: got / total });
      }
    });
    pending = update;
    onState({ phase: 'ready', progress: 1 });
    return true;
  } catch (e) {
    // Offline or GitHub unreachable: stay quiet and try again later.
    onState({ phase: 'idle', error: String(e) });
    return false;
  } finally {
    busy = false;
  }
}

export async function installAndRestart(onState: (s: Partial<UpdateState>) => void) {
  if (!pending) return;
  onState({ phase: 'installing' });
  try {
    await pending.install();
    await relaunch();
  } catch (e) {
    onState({ phase: 'error', error: String(e) });
  }
}
