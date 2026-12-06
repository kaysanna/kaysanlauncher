// Reads a small copy of a background picture to guess where the character's face is
// (so the living background can drift toward it) and which colour dominates it (so the
// glow behind the glass can match). Pure guesswork from pixels: no model, no network.

export interface ArtLook {
  /** Focus point in percent of the picture (the drift zooms toward it). */
  fx: number;
  fy: number;
  /** Dominant colour as "r, g, b". */
  glow: string;
}

const FALLBACK: ArtLook = { fx: 50, fy: 35, glow: '150, 120, 255' };
const cache = new Map<string, ArtLook>();

/** Light, warm pixels typical of illustrated skin. */
function skin(r: number, g: number, b: number) {
  return r > 150 && g > 105 && b > 85 && r >= g && g >= b && r - b >= 14 && r - b <= 95 && r - g <= 55;
}

export function lookAt(img: HTMLImageElement): ArtLook {
  const known = cache.get(img.src);
  if (known) return known;
  let look = FALLBACK;
  try {
    const W = 64;
    const H = Math.max(1, Math.round((img.naturalHeight / img.naturalWidth) * W));
    const canvas = document.createElement('canvas');
    canvas.width = W;
    canvas.height = H;
    const ctx = canvas.getContext('2d', { willReadFrequently: true })!;
    ctx.drawImage(img, 0, 0, W, H);
    const px = ctx.getImageData(0, 0, W, H).data;

    // Face: the 8x8 cell with the most skin, favouring the upper part of the picture
    // (faces sit above bodies, and a big area of skin lower down is usually not a face).
    const G = 8;
    const cells = new Float32Array(G * G);
    let skinCount = 0;
    // Glow: average of the saturated, not-too-dark pixels.
    let gr = 0, gg = 0, gb = 0, gn = 0;
    for (let y = 0; y < H; y++) {
      for (let x = 0; x < W; x++) {
        const i = (y * W + x) * 4;
        const r = px[i], g = px[i + 1], b = px[i + 2];
        if (skin(r, g, b)) {
          skinCount++;
          const cy = Math.min(G - 1, Math.floor((y / H) * G));
          const cx = Math.min(G - 1, Math.floor((x / W) * G));
          cells[cy * G + cx] += Math.max(0.1, 1.3 - 1.5 * (y / H));
        }
        const max = Math.max(r, g, b), min = Math.min(r, g, b);
        if (max > 60 && max - min > 0.18 * max) {
          gr += r; gg += g; gb += b; gn++;
        }
      }
    }
    let fx = FALLBACK.fx, fy = FALLBACK.fy;
    if (skinCount > W * H * 0.01) {
      let best = 0;
      for (let c = 1; c < cells.length; c++) if (cells[c] > cells[best]) best = c;
      fx = ((best % G) + 0.5) * (100 / G);
      fy = (Math.floor(best / G) + 0.5) * (100 / G);
    }
    let glow = FALLBACK.glow;
    if (gn > 12) {
      // Lift the average a little so the glow reads as colour, not mud.
      const lift = (v: number) => Math.min(255, Math.round((v / gn) * 1.15 + 18));
      glow = `${lift(gr)}, ${lift(gg)}, ${lift(gb)}`;
    }
    // A guess near the edge would make the zoom slide off the picture; keep it central.
    const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
    look = { fx: Math.round(clamp(fx, 25, 75)), fy: Math.round(clamp(fy, 18, 60)), glow };
  } catch {
    // A picture from another origin can't be read; keep the defaults.
  }
  cache.set(img.src, look);
  return look;
}
