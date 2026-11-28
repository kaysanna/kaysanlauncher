<script lang="ts">
  // Character artwork behind the glass: Azurepro tuning art / kaysanrooms mindscape art.
  // Two stacked layers crossfade so a change never flashes the flat page.
  import { convertFileSrc } from '@tauri-apps/api/core';
  import { api, type Artwork } from './api';
  import { inTauri } from './mock';

  let { game, enabled = true }: { game: string; enabled?: boolean } = $props();

  const HOLD_MS = 24_000;
  let art = $state<Artwork[]>([]);
  let layers = $state<[string | null, string | null]>([null, null]);
  let front = $state(0);
  let index = 0;
  let timer: ReturnType<typeof setInterval> | undefined;

  function shuffle<T>(list: T[]) {
    const a = [...list];
    for (let i = a.length - 1; i > 0; i--) {
      const j = Math.floor(Math.random() * (i + 1));
      [a[i], a[j]] = [a[j], a[i]];
    }
    return a;
  }

  function show(path: string) {
    const src = inTauri ? convertFileSrc(path) : path;
    const img = new Image();
    img.onload = () => {
      const back = front === 0 ? 1 : 0;
      layers[back] = src;
      front = back;
    };
    img.src = src;
  }

  function next() {
    if (!art.length) return;
    index = (index + 1) % art.length;
    show(art[index].path);
  }

  $effect(() => {
    const id = game;
    const on = enabled;
    clearInterval(timer);
    art = [];
    layers = [null, null];
    if (!on) return;
    let cancelled = false;
    api
      .artwork(id)
      .then((list) => {
        if (cancelled) return;
        art = shuffle(list);
        index = 0;
        if (art.length) {
          show(art[0].path);
          if (art.length > 1) timer = setInterval(next, HOLD_MS);
        }
      })
      .catch(() => {});
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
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
    object-position: 70% 30%;
    opacity: 0;
    transform: scale(1.04);
    transition: opacity 1.6s ease, transform 26s linear;
  }
  img.on {
    opacity: 1;
    transform: scale(1);
  }
  /* Keeps the title, cards and action bar readable over bright art: dark on the left
     where the text sits, lighter on the right where the character shows through. */
  .shade {
    position: absolute;
    inset: 0;
    background:
      linear-gradient(90deg,
        color-mix(in srgb, var(--glass-page-bg) 90%, transparent) 0%,
        color-mix(in srgb, var(--glass-page-bg) 74%, transparent) 40%,
        color-mix(in srgb, var(--glass-page-bg) 56%, transparent) 72%,
        color-mix(in srgb, var(--glass-page-bg) 46%, transparent) 100%),
      linear-gradient(0deg, color-mix(in srgb, var(--glass-page-bg) 75%, transparent) 0%, transparent 34%);
  }
  @media (prefers-reduced-motion: reduce) {
    img { transition: opacity 0.4s ease; transform: none; }
  }
</style>
