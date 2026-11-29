<script lang="ts">
  // Character artwork behind the glass: Azurepro tuning art / kaysanrooms mindscape art.
  // Two stacked layers crossfade so a change never flashes the flat page. Which images
  // show, and for how long, comes from the per-game choices in Settings.
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { api, type Artwork } from './api';
  import { inTauri } from './mock';
  import { artPrefs, isShown } from './artprefs.svelte';

  let { game, enabled = true, current = $bindable(null) }: { game: string; enabled?: boolean; current?: string | null } = $props();

  let all = $state<Artwork[]>([]);
  let layers = $state<[string | null, string | null]>([null, null]);
  let front = $state(0);
  let index = 0;
  let timer: ReturnType<typeof setInterval> | undefined;

  // Shuffled once per load; filtering keeps that order so toggles don't reshuffle.
  let art = $derived(all.filter((a) => isShown(game, a.path)));

  function shuffle<T>(list: T[]) {
    const a = [...list];
    for (let i = a.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [a[i], a[j]] = [a[j], a[i]];
    }
    return a;
  }

  function show(a: Artwork) {
    const src = inTauri ? convertFileSrc(a.path) : a.path;
    const img = new Image();
    img.onload = () => {
      const back = front === 0 ? 1 : 0;
      layers[back] = src;
      front = back;
      current = a.name;
    };
    img.src = src;
  }

  function next() {
    if (!art.length) return;
    index = (index + 1) % art.length;
    show(art[index]);
  }

  // Load the list for this game.
  $effect(() => {
    const id = game;
    const on = enabled;
    all = [];
    layers = [null, null];
    if (!on) return;
    let cancelled = false;
    api
      .artwork(id)
      .then((list) => {
        if (!cancelled) all = shuffle(list);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  });

  // (Re)start the slideshow whenever the visible set or the interval changes.
  $effect(() => {
    const list = art;
    const seconds = artPrefs.interval;
    clearInterval(timer);
    if (!list.length) {
      layers = [null, null];
      current = null;
      return;
    }
    index = 0;
    show(list[0]);
    if (list.length > 1 && seconds > 0) timer = setInterval(next, seconds * 1000);
    return () => clearInterval(timer);
  });
</script>

{#if art.length}
  <div class="backdrop-art" aria-hidden="true">
    {#each layers as src, i (i)}
      {#if src}<img class:on={front === i} {src} alt="" draggable="false" />{/if}
    {/each}
    <div class="shade"></div>
  </div>
{/if}

<style>
  .backdrop-art {
    position: fixed;
    inset: 0;
    z-index: -1;
    pointer-events: none;
    overflow: hidden;
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: 50% 50%;
    opacity: 0;
    transform: scale(1.015);
    transition: opacity 1.6s ease, transform 26s linear;
  }
  img.on {
    opacity: 1;
    transform: scale(1);
  }
  /* A light shade only: the art keeps its colour, and the panels' own smoked glass
     (app.css) carries the legibility. Slightly deeper behind the title (top-left)
     and under the action bar (bottom). */
  .shade {
    position: absolute;
    inset: 0;
    background:
      linear-gradient(0deg, color-mix(in srgb, var(--glass-page-bg) 45%, transparent) 0%, transparent 28%),
      color-mix(in srgb, var(--glass-page-bg) 14%, transparent);
  }
  @media (prefers-reduced-motion: reduce) {
    img { transition: opacity 0.4s ease; transform: none; }
  }
</style>
