// Which background artworks each player wants, and how long each one stays.
// Saved in this browser profile (per player), keyed by file name so the choice
// survives the server folder moving or the art being updated in place.

const KEY = 'art-prefs-v1';

export interface ArtPrefs {
  /** game id -> lower-case file names the player switched off */
  hidden: Record<string, string[]>;
  /** seconds per artwork; 0 = stay on one */
  interval: number;
}

function load(): ArtPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (raw && typeof raw === 'object') {
      return { hidden: raw.hidden ?? {}, interval: typeof raw.interval === 'number' ? raw.interval : 24 };
    }
  } catch {}
  return { hidden: {}, interval: 24 };
}

export const artPrefs = $state<ArtPrefs>(load());

function save() {
  try {
    localStorage.setItem(KEY, JSON.stringify(artPrefs));
  } catch {}
}

export function fileKey(path: string) {
  return (path.split(/[\\/]/).pop() ?? path).toLowerCase();
}

export function isShown(game: string, path: string) {
  return !(artPrefs.hidden[game] ?? []).includes(fileKey(path));
}

export function setShown(game: string, path: string, shown: boolean) {
  const key = fileKey(path);
  const list = (artPrefs.hidden[game] ?? []).filter((k) => k !== key);
  if (!shown) list.push(key);
  artPrefs.hidden[game] = list;
  save();
}

export function setAll(game: string, paths: string[], shown: boolean) {
  artPrefs.hidden[game] = shown ? [] : paths.map(fileKey);
  save();
}

export function setInterval(seconds: number) {
  artPrefs.interval = seconds;
  save();
}
