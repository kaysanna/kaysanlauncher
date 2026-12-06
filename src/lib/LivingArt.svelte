<script lang="ts">
  // The living background's picture, drawn with WebGL on a grid mesh so the still art
  // can move like an animated sprite (the idea behind SpookyGhost's grid animations):
  //  - breathing: a slow zoom of the area just below the face (chest), fading out
  //    with distance, so the picture seems to breathe;
  //  - sway: a gentle wave through hair and clothes around the face, but not on it;
  //  - drift: a slow zoom toward the face and back, along a per-picture path;
  //  - parallax: the picture shifts slightly against the mouse;
  //  - focus-in: a new picture fades in from a blur.
  // Only the texture lookup is bent, never the mesh edges, so no gaps can open.
  import { onMount } from 'svelte';

  export interface Layer {
    src: string;
    fx: number; // focus (face) in % of the picture
    fy: number;
    seed: number;
  }

  let { layers, front, onfail }: { layers: [Layer | null, Layer | null]; front: number; onfail: () => void } = $props();

  let canvas: HTMLCanvasElement;

  const VERT = `#version 300 es
  in vec2 a_pos;
  out vec2 v_p;
  void main() {
    v_p = a_pos;
    gl_Position = vec4(a_pos.x * 2.0 - 1.0, 1.0 - a_pos.y * 2.0, 0.0, 1.0);
  }`;

  // Deformation happens per pixel on the lookup coordinate (the mesh is fine enough
  // either way); everything is in screen space 0..1 before the cover fit.
  const FRAG = `#version 300 es
  precision highp float;
  in vec2 v_p;
  out vec4 o;
  uniform sampler2D u_tex;
  uniform float u_time, u_alpha, u_blur, u_seed;
  uniform vec2 u_focus, u_cover, u_offset, u_parallax;
  void main() {
    vec2 p = v_p;
    float t = u_time;
    float aspect = u_cover.y; // screen h/w ratio helper for round falloffs
    vec2 face = u_focus;
    vec2 chest = face + vec2(0.0, 0.2);
    // breathing: zoom around the chest, strongest there, gone 30% of the screen away
    vec2 dc = p - chest; dc.y *= aspect;
    float wb = exp(-dot(dc, dc) / 0.03);
    float breath = 0.012 * sin(t * 6.2831 / 4.6 + u_seed);
    p -= (p - chest) * breath * wb;
    // sway: hair and clothes around the face, not the face itself
    vec2 df = v_p - face; df.y *= aspect;
    float r = length(df);
    float ws = smoothstep(0.07, 0.2, r) * (1.0 - smoothstep(0.35, 0.75, r));
    p.x += ws * 0.0045 * sin(v_p.y * 9.0 + t * 1.15 + u_seed);
    p.y += ws * 0.002 * sin(v_p.x * 7.0 + t * 0.9 + u_seed * 1.7);
    // drift: zoom toward the face and back (ping-pong, eased), with a little pan
    float k = 0.5 - 0.5 * cos(t * 6.2831 / (64.0 + u_seed * 8.0));
    float zoom = 1.05 + 0.08 * k;
    vec2 pan = vec2(sin(u_seed * 3.1), cos(u_seed * 2.3)) * 0.01 * (k - 0.5);
    p = face + (p - face) / zoom + pan + u_parallax;
    // object-fit: cover
    vec2 uv = vec2(p.x * u_offset.x + (1.0 - u_offset.x) * 0.5, p.y * u_offset.y + (1.0 - u_offset.y) * 0.5);
    vec4 c = texture(u_tex, clamp(uv, 0.0, 1.0), u_blur);
    o = vec4(c.rgb, u_alpha);
  }`;

  onMount(() => {
    const gl = canvas.getContext('webgl2', { premultipliedAlpha: false, antialias: false, alpha: true });
    if (!gl) return onfail();
    const compile = (type: number, src: string) => {
      const s = gl.createShader(type)!;
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) throw new Error(gl.getShaderInfoLog(s) ?? 'shader');
      return s;
    };
    let prog: WebGLProgram;
    try {
      prog = gl.createProgram()!;
      gl.attachShader(prog, compile(gl.VERTEX_SHADER, VERT));
      gl.attachShader(prog, compile(gl.FRAGMENT_SHADER, FRAG));
      gl.linkProgram(prog);
      if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) throw new Error('link');
    } catch {
      return onfail();
    }
    gl.useProgram(prog);

    // Grid mesh: 40 x 24 cells as a triangle list.
    const GX = 40, GY = 24;
    const verts: number[] = [];
    for (let y = 0; y < GY; y++)
      for (let x = 0; x < GX; x++) {
        const x0 = x / GX, x1 = (x + 1) / GX, y0 = y / GY, y1 = (y + 1) / GY;
        verts.push(x0, y0, x1, y0, x0, y1, x1, y0, x1, y1, x0, y1);
      }
    const buf = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, buf);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(verts), gl.STATIC_DRAW);
    const loc = gl.getAttribLocation(prog, 'a_pos');
    gl.enableVertexAttribArray(loc);
    gl.vertexAttribPointer(loc, 2, gl.FLOAT, false, 0, 0);
    const u = (n: string) => gl.getUniformLocation(prog, n);
    const U = { time: u('u_time'), alpha: u('u_alpha'), blur: u('u_blur'), seed: u('u_seed'), focus: u('u_focus'), cover: u('u_cover'), offset: u('u_offset'), parallax: u('u_parallax') };
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);

    // Textures by src, with when each became the front picture (for fade and focus-in).
    const tex = new Map<string, { t: WebGLTexture; w: number; h: number; ready: boolean }>();
    const load = (src: string) => {
      if (tex.has(src)) return;
      const entry = { t: gl.createTexture()!, w: 1, h: 1, ready: false };
      tex.set(src, entry);
      const img = new Image();
      img.crossOrigin = 'anonymous';
      img.onload = () => {
        try {
          gl.bindTexture(gl.TEXTURE_2D, entry.t);
          gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, img);
          gl.generateMipmap(gl.TEXTURE_2D);
          gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
          gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
          gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
          gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
          entry.w = img.naturalWidth;
          entry.h = img.naturalHeight;
          entry.ready = true;
        } catch {
          onfail(); // e.g. a local file the asset protocol won't share with WebGL
        }
      };
      // Not shareable with WebGL (no CORS on a local file): use the CSS version instead.
      img.onerror = () => onfail();
      img.src = src;
    };

    let frontSince = performance.now();
    let lastFront = -1;
    let lastSrc = '';

    // Parallax target from the mouse, eased in the draw loop.
    let mx = 0, my = 0, px = 0, py = 0;
    const move = (e: PointerEvent) => {
      mx = -((e.clientX / innerWidth) * 2 - 1) * 0.012;
      my = -((e.clientY / innerHeight) * 2 - 1) * 0.008;
    };
    addEventListener('pointermove', move, { passive: true });

    const dpr = Math.min(devicePixelRatio || 1, 1.5);
    const resize = () => {
      canvas.width = Math.round(innerWidth * dpr);
      canvas.height = Math.round(innerHeight * dpr);
      gl.viewport(0, 0, canvas.width, canvas.height);
    };
    resize();
    addEventListener('resize', resize);

    let frame = 0, last = 0;
    const start = performance.now();
    const draw = (now: number) => {
      frame = requestAnimationFrame(draw);
      if (now - last < 33) return; // 30 fps is plenty for slow motion
      last = now;
      const ls = layers;
      for (const l of ls) if (l) load(l.src);
      const cur = ls[front];
      if (front !== lastFront || (cur && cur.src !== lastSrc)) {
        frontSince = now;
        lastFront = front;
        lastSrc = cur?.src ?? '';
      }
      px += (mx - px) * 0.06;
      py += (my - py) * 0.06;
      const t = (now - start) / 1000;
      const fade = Math.min(1, (now - frontSince) / 1600);
      gl.clearColor(0, 0, 0, 0);
      gl.clear(gl.COLOR_BUFFER_BIT);
      const W = canvas.width, H = canvas.height;
      const order: [Layer | null, number][] = [[ls[front === 0 ? 1 : 0], 1], [cur, fade]];
      for (const [l, alpha] of order) {
        if (!l || alpha <= 0) continue;
        const e = tex.get(l.src);
        if (!e?.ready) continue;
        // cover fit: the share of the texture visible along each axis
        const sa = W / H, ia = e.w / e.h;
        const ox = sa > ia ? 1 : sa / ia;
        const oy = sa > ia ? ia / sa : 1;
        gl.bindTexture(gl.TEXTURE_2D, e.t);
        gl.uniform1f(U.time, t);
        gl.uniform1f(U.alpha, alpha);
        gl.uniform1f(U.blur, l === cur ? (1 - Math.min(1, (now - frontSince) / 2400)) * 4 : 0);
        gl.uniform1f(U.seed, l.seed);
        // The face was found in picture coordinates; the shader works in screen space.
        gl.uniform2f(U.focus, (l.fx / 100 - (1 - ox) / 2) / ox, (l.fy / 100 - (1 - oy) / 2) / oy);
        gl.uniform2f(U.cover, 1, H / W);
        gl.uniform2f(U.offset, ox, oy);
        gl.uniform2f(U.parallax, px, py);
        gl.drawArrays(gl.TRIANGLES, 0, verts.length / 2);
      }
    };
    frame = requestAnimationFrame(draw);

    return () => {
      cancelAnimationFrame(frame);
      removeEventListener('pointermove', move);
      removeEventListener('resize', resize);
      for (const e of tex.values()) gl.deleteTexture(e.t);
      gl.getExtension('WEBGL_lose_context')?.loseContext();
    };
  });
</script>

<canvas class="living" bind:this={canvas}></canvas>

<style>
  .living {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
  }
</style>
