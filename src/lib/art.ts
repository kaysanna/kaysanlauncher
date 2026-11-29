// Background artwork: the art bundled with the launcher (static/art, listed in
// manifest.json) plus anything from the game's server files or the player's own
// art folder (via the backend). Bundled images win when the same artwork exists in
// both places, so each character appears once.
import { convertFileSrc } from '@tauri-apps/api/core';
import { api, type Artwork } from './api';
import { inTauri } from './mock';

let manifest: Promise<Record<string, string[]>> | null = null;

function stem(path: string) {
  return (path.split(/[\\/]/).pop() ?? path).replace(/\.[^.]+$/, '').toLowerCase();
}

/** "<id>_<Name>" -> "Name" with spaces; anything else -> the file name. */
export function artName(path: string) {
  const s = (path.split(/[\\/]/).pop() ?? path).replace(/\.[^.]+$/, '');
  const m = s.match(/^\d+_(.+)$/);
  return (m ? m[1] : s).replace(/_/g, ' ');
}

function bundled(game: string): Promise<Artwork[]> {
  manifest ??= fetch('/art/manifest.json')
    .then((r) => (r.ok ? r.json() : {}))
    .catch(() => ({}));
  return manifest.then((m) => (m[game] ?? []).map((f) => ({ path: `/art/${game}/${f}`, name: artName(f) })));
}

export async function artworkFor(game: string): Promise<Artwork[]> {
  const [mine, local] = await Promise.all([bundled(game), api.artwork(game).catch(() => [] as Artwork[])]);
  const have = new Set(mine.map((a) => stem(a.path)));
  return [...mine, ...local.filter((a) => !have.has(stem(a.path)))];
}

/** Bundled art is served by the app; local files go through the asset protocol. */
export function artSrc(path: string) {
  return path.startsWith('/') || !inTauri ? path : convertFileSrc(path);
}
