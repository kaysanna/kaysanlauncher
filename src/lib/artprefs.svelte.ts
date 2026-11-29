// Which background artworks each player wants, and how long each one stays.
// Saved in this browser profile (per player), keyed by file name so the choice
// survives the server folder moving or the art being updated in place.

const KEY = 'art-prefs-v1';

/** Artwork that starts switched off (male characters); players can turn it on in
 *  Settings. Lower-case file-name prefixes, matched against bundled and local files. */
export const DEFAULT_OFF: Record<string, string[]> = {
  azurepro: ['199002_'], // Starborn B
  // Male agents (gender 1 in AvatarBaseTemplateTb) and the male Proxy variant.
  kaysanrooms: [
    '1081_', '1111_', '1121_', '1141_', '1161_', '1201_', '1271_', '1291_', '1421_', '1441_',
    '1471_', '1531_', '1631_', '1551_pyrois_male',
  ],
};

export interface ArtPrefs {
  /** game id -> lower-case file names the player switched off */
  hidden: Record<string, string[]>;
  /** game id -> lower-case file names the player switched on although they start off */
  shown: Record<string, string[]>;
  /** seconds per artwork; 0 = stay on one */
  interval: number;
}

function load(): ArtPrefs {
  try {
    const raw = JSON.parse(localStorage.getItem(KEY) ?? 'null');
    if (raw && typeof raw === 'object') {
      return { hidden: raw.hidden ?? {}, shown: raw.shown ?? {}, interval: typeof raw.interval === 'number' ? raw.interval : 24 };
    }
  } catch {}
  return { hidden: {}, shown: {}, interval: 24 };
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

function offByDefault(game: string, key: string) {
  return (DEFAULT_OFF[game] ?? []).some((p) => key.startsWith(p));
}

export function isShown(game: string, path: string) {
  const key = fileKey(path);
  if (offByDefault(game, key)) return (artPrefs.shown[game] ?? []).includes(key);
  return !(artPrefs.hidden[game] ?? []).includes(key);
}

export function setShown(game: string, path: string, shown: boolean) {
  const key = fileKey(path);
  if (offByDefault(game, key)) {
    const on = (artPrefs.shown[game] ?? []).filter((k) => k !== key);
    if (shown) on.push(key);
    artPrefs.shown[game] = on;
  } else {
    const off = (artPrefs.hidden[game] ?? []).filter((k) => k !== key);
    if (!shown) off.push(key);
    artPrefs.hidden[game] = off;
  }
  save();
}

export function setAll(game: string, paths: string[], shown: boolean) {
  const keys = paths.map(fileKey);
  artPrefs.hidden[game] = shown ? [] : keys.filter((k) => !offByDefault(game, k));
  artPrefs.shown[game] = shown ? keys.filter((k) => offByDefault(game, k)) : [];
  save();
}

export function setInterval(seconds: number) {
  artPrefs.interval = seconds;
  save();
}
