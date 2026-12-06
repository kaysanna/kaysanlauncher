<script lang="ts">
  // Character artwork behind the glass: Azurepro tuning art / kaysanrooms mindscape art.
  // Two stacked layers crossfade so a change never flashes the flat page. Which images
  // show, and for how long, comes from the per-game choices in Settings.
  import type { Artwork } from './api';
  import { artPrefs, isShown } from './artprefs.svelte';
  import { artworkFor, artSrc } from './art';
  import { lookAt } from './artlook';
  import LivingArt, { type Layer } from './LivingArt.svelte';

  // `alive` (Settings > Living background): the art drifts toward the character's face,
  // follows the mouse a little, a matching colour glow breathes behind it, soft bokeh
  // floats over it and new pictures come into focus. Off by default: every glass panel
  // refracts the art, so any motion behind them makes the GPU redraw each panel.
  let { game, enabled = true, alive = false, current = $bindable(null) }: { game: string; enabled?: boolean; alive?: boolean; current?: string | null } = $props();

  let all = $state<Artwork[]>([]);
  let layers = $state<[string | null, string | null]>([null, null]);
  // Per-image drift (focus point, path, speed) so consecutive pictures don't move alike.
  let drifts = $state<[string, string]>(['', '']);
  let glow = $state('150, 120, 255');
  // What the WebGL picture needs per layer; when WebGL can't run, the CSS drift is used.
  let living = $state<[Layer | null, Layer | null]>([null, null]);
  let glFailed = $state(false);
  let useGl = $derived(alive && !glFailed);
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

  function driftFor(fx: number, fy: number) {
    const r = (n: number) => ((Math.random() * 2 - 1) * n).toFixed(2);
    return `--fx:${fx}%;--fy:${fy}%;--dx0:${r(1.2)}%;--dy0:${r(0.9)}%;--dx1:${r(1.2)}%;--dy1:${r(0.9)}%;--drift:${(30 + Math.random() * 12).toFixed(1)}s`;
  }

  function show(a: Artwork) {
    const src = artSrc(a.path);
    const img = new Image();
    img.onload = () => {
      const look = lookAt(img);
      const back = front === 0 ? 1 : 0;
      layers[back] = src;
      drifts[back] = driftFor(look.fx, look.fy);
      living[back] = { src, fx: look.fx, fy: look.fy, seed: Math.random() * 6 };
      glow = look.glow;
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
    living = [null, null];
    if (!on) return;
    let cancelled = false;
    artworkFor(id)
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

  const reducedMotion = typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

  // Mouse parallax: the art shifts a few pixels against the pointer, eased, and only
  // animates while it is catching up, so a still mouse costs nothing.
  let stage = $state<HTMLDivElement>();
  $effect(() => {
    const el = stage;
    if (!alive || useGl || !el || reducedMotion) return;
    const MAX = 16;
    let tx = 0, ty = 0, x = 0, y = 0, frame = 0;
    const step = () => {
      x += (tx - x) * 0.08;
      y += (ty - y) * 0.08;
      el.style.transform = `translate3d(${x.toFixed(2)}px, ${y.toFixed(2)}px, 0)`;
      frame = Math.abs(tx - x) + Math.abs(ty - y) > 0.05 ? requestAnimationFrame(step) : 0;
    };
    const move = (e: PointerEvent) => {
      tx = -((e.clientX / innerWidth) * 2 - 1) * MAX;
      ty = -((e.clientY / innerHeight) * 2 - 1) * MAX * 0.7;
      if (!frame) frame = requestAnimationFrame(step);
    };
    const leave = () => {
      tx = 0;
      ty = 0;
      if (!frame) frame = requestAnimationFrame(step);
    };
    addEventListener('pointermove', move, { passive: true });
    document.documentElement.addEventListener('pointerleave', leave);
    return () => {
      removeEventListener('pointermove', move);
      document.documentElement.removeEventListener('pointerleave', leave);
      cancelAnimationFrame(frame);
      el.style.transform = '';
    };
  });

  // Bokeh: soft out-of-focus lights drifting upward, drawn at 30 fps on one canvas.
  let canvas = $state<HTMLCanvasElement>();
  $effect(() => {
    const cv = canvas;
    const tint = glow;
    if (!alive || !cv || reducedMotion) return;
    const ctx = cv.getContext('2d')!;
    const dpr = Math.min(devicePixelRatio || 1, 2);
    const resize = () => {
      cv.width = Math.round(innerWidth * dpr);
      cv.height = Math.round(innerHeight * dpr);
    };
    resize();
    addEventListener('resize', resize);
    const N = 34;
    const dots = Array.from({ length: N }, () => ({
      x: Math.random(),
      y: Math.random(),
      r: 3 + Math.random() * 11,
      a: 0.05 + Math.random() * 0.17,
      v: 0.004 + Math.random() * 0.012,
      sway: Math.random() * Math.PI * 2,
      warm: Math.random() < 0.55,
    }));
    let frame = 0, last = 0;
    const draw = (t: number) => {
      frame = requestAnimationFrame(draw);
      if (t - last < 33) return;
      const dt = Math.min(0.1, (t - last) / 1000);
      last = t;
      const w = cv.width, h = cv.height;
      ctx.clearRect(0, 0, w, h);
      for (const d of dots) {
        d.y -= d.v * dt;
        d.sway += dt * 0.5;
        if (d.y < -0.05) {
          d.y = 1.05;
          d.x = Math.random();
        }
        const x = (d.x + Math.sin(d.sway) * 0.012) * w;
        const y = d.y * h;
        const r = d.r * dpr;
        const g = ctx.createRadialGradient(x, y, 0, x, y, r);
        const c = d.warm ? tint : '255, 255, 255';
        g.addColorStop(0, `rgba(${c}, ${d.a})`);
        g.addColorStop(1, `rgba(${c}, 0)`);
        ctx.fillStyle = g;
        ctx.beginPath();
        ctx.arc(x, y, r, 0, Math.PI * 2);
        ctx.fill();
      }
    };
    frame = requestAnimationFrame(draw);
    return () => {
      cancelAnimationFrame(frame);
      removeEventListener('resize', resize);
      ctx.clearRect(0, 0, cv.width, cv.height);
    };
  });
</script>

{#if art.length}
  <div class="backdrop-art" class:alive aria-hidden="true" style="--glow: {glow}">
    <div class="stage" bind:this={stage}>
      {#if useGl && !reducedMotion}
        <LivingArt layers={living} {front} onfail={() => (glFailed = true)} />
      {:else}
        {#each layers as src, i (i)}
          {#if src}<img class:on={front === i} {src} style={alive ? drifts[i] : undefined} alt="" draggable="false" />{/if}
        {/each}
      {/if}
    </div>
    {#if alive}
      <div class="glow"></div>
      <canvas class="bokeh" bind:this={canvas}></canvas>
    {/if}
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
  .stage {
    position: absolute;
    inset: 0;
    will-change: transform;
  }
  img {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    object-fit: cover;
    object-position: 50% 50%;
    opacity: 0;
    /* Crossfade only when still. Motion behind the glass costs a redraw of every panel. */
    transition: opacity 1.6s ease;
  }
  img.on {
    opacity: 1;
  }
  /* Living background. Zoomed in enough that the edges never show while it drifts and
     follows the mouse; each picture zooms toward its (guessed) face and back. New
     pictures come into focus from a soft blur. */
  .alive .stage {
    inset: -24px;
  }
  .alive img {
    transform-origin: var(--fx, 50%) var(--fy, 35%);
    animation: drift var(--drift, 36s) ease-in-out infinite alternate;
    filter: blur(14px) saturate(1.15);
    transition: opacity 1.6s ease, filter 2.4s ease;
  }
  .alive img.on {
    filter: blur(0) saturate(1);
  }
  @keyframes drift {
    from { transform: scale(1.04) translate(var(--dx0, 0%), var(--dy0, 0%)); }
    to { transform: scale(1.13) translate(var(--dx1, 0%), var(--dy1, 0%)); }
  }
  /* A soft glow in the picture's own colour, slowly breathing. */
  .glow {
    position: absolute;
    inset: 0;
    background:
      radial-gradient(60% 55% at 18% 22%, rgba(var(--glow), 0.32), transparent 70%),
      radial-gradient(55% 50% at 85% 80%, rgba(var(--glow), 0.24), transparent 70%);
    mix-blend-mode: soft-light;
    animation: breathe 9s ease-in-out infinite alternate;
    transition: background 2s ease;
  }
  @keyframes breathe {
    from { opacity: 0.45; }
    to { opacity: 1; }
  }
  .bokeh {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    mix-blend-mode: screen;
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
    img { transition: opacity 0.4s ease; }
    .alive img { animation: none; filter: none; }
    .glow { animation: none; }
  }
</style>
