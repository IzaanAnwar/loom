// The words painted in the world (desk cards, plaques, boards, banners) on one shared sheet. Text is set small in
// the system face, snapped to whole pixels, then scaled up nearest-neighbour, so it reads as pixel lettering that
// matches the blocks. The top of the sheet holds the world's signs and is cleared with the world; desk cards
// come from a fixed pool below it, counted by use, so homes can come and go for ever without filling the sheet.
import * as THREE from 'three';

const W = 2048,
  H = 1024;
/** Rows above this hold the world's signs; the pool of desk cards sits below. */
const SHELF_H = 512;
export const CARD_W = 128,
  CARD_H = 48;
const CARD_COLS = Math.floor(W / (CARD_W + 2)),
  CARD_ROWS = Math.floor((H - SHELF_H) / (CARD_H + 2));

export interface Slot {
  x: number;
  y: number;
  w: number;
  h: number;
  /** Its uv rectangle [u0, v0, u1, v1], v from the bottom as uploaded. */
  rect: [number, number, number, number];
}

export type Draw = (g: CanvasRenderingContext2D, w: number, h: number) => void;

export const FONT = (px: number, weight = 800) => `${weight} ${px}px -apple-system, "SF Pro Text", Helvetica, Arial, sans-serif`;

/** Text that fits a width: the size shrinks until it does. */
export function fitText(g: CanvasRenderingContext2D, text: string, x: number, y: number, maxW: number, px: number, weight = 800, align: CanvasTextAlign = 'center') {
  let size = px;
  g.font = FONT(size, weight);
  while (size > 6 && g.measureText(text).width > maxW) g.font = FONT(--size, weight);
  g.textAlign = align;
  g.textBaseline = 'middle';
  g.fillText(text, x, y);
}

/** Words wrapped into lines of at most `maxW`. */
export function wrap(g: CanvasRenderingContext2D, text: string, maxW: number): string[] {
  const out: string[] = [];
  let line = '';
  for (const w of text.split(' ')) {
    const t = line ? `${line} ${w}` : w;
    if (g.measureText(t).width > maxW && line) {
      out.push(line);
      line = w;
    } else line = t;
  }
  if (line) out.push(line);
  return out;
}

const rectOf = (x: number, y: number, w: number, h: number): Slot['rect'] => [x / W, 1 - (y + h) / H, (x + w) / W, 1 - y / H];

/** Where shelf slots go: left to right, a new shelf when a row is full. Pure, so it is tested without a canvas. */
export class Shelves {
  private y = 0;
  private rowH = 0;
  private x = 0;

  reset() {
    this.x = this.y = this.rowH = 0;
  }

  /** A w×h slot, or null once the shelf area is full. */
  take(w: number, h: number): Slot | null {
    if (this.x + w > W) {
      this.y += this.rowH + 2;
      this.rowH = 0;
      this.x = 0;
    }
    if (this.y + h > SHELF_H) return null;
    const s = { x: this.x, y: this.y, w, h, rect: rectOf(this.x, this.y, w, h) };
    this.x += w + 2;
    this.rowH = Math.max(this.rowH, h);
    return s;
  }
}

/** Desk cards by text, counted by use; a card nobody shows is free for the next text. Pure, like Shelves. */
export class CardPool {
  private byText = new Map<string, { i: number; uses: number }>();
  private free: number[] = Array.from({ length: CARD_COLS * CARD_ROWS }, (_, i) => CARD_COLS * CARD_ROWS - 1 - i);

  /** The card for `text`, and whether it is new (to be painted); null when every card is in use. */
  take(text: string): { slot: Slot; fresh: boolean } | null {
    const had = this.byText.get(text);
    if (had) {
      had.uses++;
      return { slot: this.slotOf(had.i), fresh: false };
    }
    const i = this.free.pop();
    if (i === undefined) return null;
    this.byText.set(text, { i, uses: 1 });
    return { slot: this.slotOf(i), fresh: true };
  }

  give(text: string) {
    const had = this.byText.get(text);
    if (!had || --had.uses > 0) return;
    this.byText.delete(text);
    this.free.push(had.i);
  }

  get inUse() {
    return this.byText.size;
  }

  private slotOf(i: number): Slot {
    const x = (i % CARD_COLS) * (CARD_W + 2),
      y = SHELF_H + Math.floor(i / CARD_COLS) * (CARD_H + 2);
    return { x, y, w: CARD_W, h: CARD_H, rect: rectOf(x, y, CARD_W, CARD_H) };
  }
}

export class SignSheet {
  readonly texture: THREE.CanvasTexture;
  private ctx: CanvasRenderingContext2D;
  readonly shelves = new Shelves();
  readonly cards = new CardPool();

  constructor() {
    const sheet = document.createElement('canvas');
    sheet.width = W;
    sheet.height = H;
    this.ctx = sheet.getContext('2d')!;
    this.ctx.imageSmoothingEnabled = false;
    this.texture = new THREE.CanvasTexture(sheet);
    this.texture.colorSpace = THREE.SRGBColorSpace;
    this.texture.magFilter = THREE.NearestFilter;
    this.texture.minFilter = THREE.LinearMipmapLinearFilter;
    this.texture.anisotropy = 8;
  }

  /** Clears the world's signs; the desk cards stay. */
  resetShelves() {
    this.shelves.reset();
    this.ctx.clearRect(0, 0, W, SHELF_H);
    this.texture.needsUpdate = true;
  }

  /** A painted shelf slot, or null once the shelf is full. */
  sign(w: number, h: number, scale: number, draw: Draw): Slot | null {
    const s = this.shelves.take(w, h);
    return s && this.paint(s, scale, draw);
  }

  /** The desk card for `text`; give it back with `cards.give` when its desk goes. */
  card(text: string): Slot | null {
    const got = this.cards.take(text);
    if (!got) return null;
    if (got.fresh)
      this.paint(got.slot, 2, (c, w, h) => {
        c.fillStyle = '#FFFDF6';
        c.fillRect(0, 0, w, h);
        c.fillStyle = '#D8CFBD';
        c.fillRect(0, h - 2, w, 2);
        c.fillStyle = '#1E2028';
        fitText(c, text, w / 2, h / 2 + 1, w - 4, 17, 800);
      });
    return got.slot;
  }

  /** Draws at 1/`scale`, snaps every pixel's alpha, then blows it up into the slot. */
  paint(s: Slot, scale: number, draw: Draw): Slot {
    const lw = Math.round(s.w / scale),
      lh = Math.round(s.h / scale);
    const c = document.createElement('canvas');
    c.width = lw;
    c.height = lh;
    const g = c.getContext('2d')!;
    draw(g, lw, lh);
    const img = g.getImageData(0, 0, lw, lh),
      d = img.data;
    for (let i = 3; i < d.length; i += 4) d[i] = d[i] > 110 ? 255 : 0;
    g.putImageData(img, 0, 0);
    this.ctx.clearRect(s.x, s.y, s.w, s.h);
    this.ctx.drawImage(c, 0, 0, lw, lh, s.x, s.y, s.w, s.h);
    this.texture.needsUpdate = true;
    return s;
  }

  dispose() {
    this.texture.dispose();
  }
}
