// Every texture in the office is drawn in code: wood floor, rugs, soft shadows, scrolling code, light pools.
import * as THREE from 'three';

type Draw = (g: CanvasRenderingContext2D, w: number, h: number) => void;

export function canvasTexture(w: number, h: number, draw: Draw, repeat?: [number, number]): THREE.CanvasTexture {
  const c = document.createElement('canvas');
  c.width = w;
  c.height = h;
  draw(c.getContext('2d')!, w, h);
  const t = new THREE.CanvasTexture(c);
  t.colorSpace = THREE.SRGBColorSpace;
  t.anisotropy = 8;
  if (repeat) {
    t.wrapS = t.wrapT = THREE.RepeatWrapping;
    t.repeat.set(repeat[0], repeat[1]);
  }
  return t;
}

/** A seeded generator, so the floor and the code look the same on every load. */
function seeded(seed: number) {
  return () => (seed = (seed * 16807) % 2147483647) / 2147483647;
}

function roundRect(g: CanvasRenderingContext2D, x: number, y: number, w: number, h: number, r: number) {
  g.beginPath();
  g.moveTo(x + r, y);
  g.arcTo(x + w, y, x + w, y + h, r);
  g.arcTo(x + w, y + h, x, y + h, r);
  g.arcTo(x, y + h, x, y, r);
  g.arcTo(x, y, x + w, y, r);
  g.closePath();
}

function radial(stops: [number, string][]): Draw {
  return (g, w, h) => {
    const gr = g.createRadialGradient(w / 2, h / 2, 0, w / 2, h / 2, w / 2);
    for (const [at, c] of stops) gr.addColorStop(at, c);
    g.fillStyle = gr;
    g.fillRect(0, 0, w, h);
  };
}

const FONT = '-apple-system, BlinkMacSystemFont, Helvetica, Arial, sans-serif';

export function makeTextures() {
  const floor = canvasTexture(
    1024,
    1024,
    (g, w, h) => {
      const rows = 16,
        ph = h / rows,
        rnd = seeded(3);
      for (let r = 0; r < rows; r++) {
        let x = -rnd() * 300;
        while (x < w) {
          const len = 220 + rnd() * 260,
            l = 70 + rnd() * 10,
            tone = rnd() * 18;
          g.fillStyle = `hsl(${31 + rnd() * 5}, ${30 + rnd() * 8}%, ${l - 14 - tone * 0.45}%)`;
          g.fillRect(x, r * ph, len, ph);
          g.globalAlpha = 0.07;
          for (let k = 0; k < 6; k++) {
            g.fillStyle = rnd() < 0.5 ? '#6b4a2a' : '#fff3e0';
            g.fillRect(x, r * ph + rnd() * ph, len, 1.2);
          }
          g.globalAlpha = 1;
          g.fillStyle = 'rgba(90,60,35,0.35)';
          g.fillRect(x, r * ph, 2, ph);
          x += len;
        }
        g.fillStyle = 'rgba(90,60,35,0.3)';
        g.fillRect(0, r * ph, w, 2);
      }
    },
    [6, 6],
  );
  const rug = canvasTexture(256, 256, (g, w, h) => {
    roundRect(g, 8, 8, w - 16, h - 16, 34);
    g.fillStyle = '#ffffff';
    g.fill();
    roundRect(g, 22, 22, w - 44, h - 44, 22);
    g.lineWidth = 3;
    g.strokeStyle = 'rgba(0,0,0,0.10)';
    g.stroke();
  });
  const blob = canvasTexture(128, 128, radial([[0, 'rgba(0,0,0,0.55)'], [0.55, 'rgba(0,0,0,0.22)'], [1, 'rgba(0,0,0,0)']]));
  // the disc under a carried roommate: a dark core and a light rim, so it reads on any rug
  const carry = canvasTexture(
    128,
    128,
    radial([[0, 'rgba(20,14,10,0.62)'], [0.62, 'rgba(20,14,10,0.5)'], [0.7, 'rgba(255,255,255,0.55)'], [0.78, 'rgba(255,255,255,0)']]),
  );
  const ring = canvasTexture(256, 256, (g, w, h) => {
    roundRect(g, 10, 10, w - 20, h - 20, 36);
    g.lineWidth = 9;
    g.strokeStyle = '#ffffff';
    g.setLineDash([26, 16]);
    g.stroke();
  });
  // code that scrolls on busy screens: one tall texture, shown half at a time
  const code = canvasTexture(
    256,
    512,
    (g, w, h) => {
      g.fillStyle = '#0E1A26';
      g.fillRect(0, 0, w, h);
      const rnd = seeded(9),
        cs = ['#7FD1E8', '#9BE08F', '#F29AC0', '#E8E3D3', '#F2C14E'];
      let ind = 0;
      for (let y = 10; y < h - 6; y += 15) {
        ind = Math.max(0, Math.min(4, ind + (rnd() < 0.3 ? 1 : rnd() < 0.3 ? -1 : 0)));
        let x = 12 + ind * 16;
        const n = 1 + Math.floor(rnd() * 4);
        for (let k = 0; k < n && x < w - 20; k++) {
          const len = 18 + rnd() * 70;
          g.fillStyle = cs[Math.floor(rnd() * cs.length)];
          g.fillRect(x, y, Math.min(len, w - 14 - x), 6);
          x += len + 9;
        }
      }
    },
    [1, 0.5],
  );
  const pool = canvasTexture(128, 128, radial([[0, 'rgba(255,196,120,0.85)'], [0.45, 'rgba(255,170,90,0.32)'], [1, 'rgba(255,160,80,0)']]));
  const sign = canvasTexture(1024, 256, (g, w, h) => {
    g.fillStyle = '#2E3440';
    g.fillRect(0, 0, w, h);
    g.fillStyle = '#F4EFE6';
    g.font = `600 120px ${FONT}`;
    g.textAlign = 'center';
    g.textBaseline = 'middle';
    g.fillText('loom', w / 2 - 40, h / 2 + 6);
    g.fillStyle = '#2FA7A0';
    g.beginPath();
    g.arc(w / 2 + 170, h / 2 + 8, 22, 0, 7);
    g.fill();
  });
  const art = [0, 1, 2].map((k) =>
    canvasTexture(256, 320, (g, w, h) => {
      const pal = [
        ['#F3E7D3', '#2FA7A0', '#E15D6A', '#4A80DD'],
        ['#EDE6F5', '#8C67D6', '#5FAE4E', '#2E3440'],
        ['#E6F0EC', '#5468C9', '#C25AA0', '#F2C14E'],
      ][k];
      g.fillStyle = pal[0];
      g.fillRect(0, 0, w, h);
      for (let i = 0; i < 5; i++) {
        g.fillStyle = pal[1 + (i % 3)];
        g.globalAlpha = 0.85;
        g.beginPath();
        g.arc(40 + ((i * 53) % 190), 60 + ((i * 97) % 220), 26 + ((i * 13) % 40), 0, 7);
        g.fill();
      }
      g.globalAlpha = 1;
    }),
  );
  const boardCanvas = document.createElement('canvas');
  boardCanvas.width = 512;
  boardCanvas.height = 224;
  const board = new THREE.CanvasTexture(boardCanvas);
  board.colorSpace = THREE.SRGBColorSpace;
  /** The owner's wall board: "13 need you". */
  const drawBoard = (n: number) => {
    const g = boardCanvas.getContext('2d')!,
      w = 512,
      h = 224;
    g.fillStyle = '#16181D';
    g.fillRect(0, 0, w, h);
    g.strokeStyle = '#2B2F37';
    g.lineWidth = 10;
    g.strokeRect(5, 5, w - 10, h - 10);
    g.textBaseline = 'middle';
    g.textAlign = 'left';
    const label = String(n),
      word = n === 1 ? 'needs' : 'need';
    // the number and the two words shrink together until they fit inside the frame
    const widths = (k: number) => {
      g.font = `800 ${150 * k}px ${FONT}`;
      const nw = g.measureText(label).width;
      g.font = `700 ${66 * k}px ${FONT}`;
      return { nw, ww: Math.max(g.measureText(word).width, g.measureText('you').width) };
    };
    let k = 1;
    for (let { nw, ww } = widths(k); 30 + nw + 18 * k + ww > w - 30; { nw, ww } = widths(k)) k *= 0.94;
    const { nw, ww } = widths(k),
      x = (w - (nw + 18 * k + ww)) / 2;
    g.fillStyle = n ? '#FF9A3D' : '#8FD3B0';
    g.font = `800 ${150 * k}px ${FONT}`;
    g.fillText(label, x, 120);
    g.fillStyle = n ? '#FFE2C4' : '#D6EFE2';
    g.font = `700 ${66 * k}px ${FONT}`;
    g.fillText(word, x + nw + 18 * k, 120 - 34 * k);
    g.fillText('you', x + nw + 18 * k, 120 + 34 * k);
    board.needsUpdate = true;
  };
  return { floor, rug, blob, carry, ring, code, pool, sign, art, board, drawBoard };
}

export type Textures = ReturnType<typeof makeTextures>;
