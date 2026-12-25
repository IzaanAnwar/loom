// Name tags, speech bubbles, the raised hand's "!" and Zzz over each character, and their layout on screen: the
// tag that matters more keeps its place and another that would cover it is lifted clear, with a leader line.
import * as THREE from 'three';
import type { Actor } from './actor';
import type { Pose } from './motion';
import type { Mate } from './roster';

/** Helper tags show only this close, or for the hovered roommate's team. */
const HELPER_TAGS_WITHIN = 17;
/** In a room of more than NAMES_CROWD roommates seen from farther than NAMES_ALL_WITHIN, idle and quiet ones
 *  hide their names unless they need the owner or are hovered. */
const NAMES_ALL_WITHIN = 40;
const NAMES_CROWD = 8;
/** The speech bubble's offset above its tag's centre, as office.css draws it. */
const BUBBLE_RISE = 24;
/** Pixels between two name tags once they are pulled apart. */
const TAG_GAP = 4;
/** Extra room kept around a speech bubble, for its tail and pop-in. */
const BUBBLE_PAD = 8;

interface Placed {
  x0: number;
  x1: number;
  y0: number;
  y1: number;
}

/** What the layout needs from the stage each frame. */
export interface TagView {
  t: number;
  reduced: boolean;
  hovered: string | null;
  camDistance: number;
  /** How many roommates are in the room. */
  crowd: number;
  mate: (a: Actor) => Mate | undefined;
}

const esc = (s: string) => s.replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]!);
const firstWords = (t: string) => (t.length > 58 ? `${t.slice(0, 56).replace(/\s+\S*$/, '')}…` : t);
const vendor = (rt?: string) => (rt === 'codex' ? 'Codex' : rt === 'claude' ? 'Claude' : '');

const SEEN = new THREE.Vector3();

export class Tags {
  private shown: Actor[] = [];
  private placed: Placed[] = [];

  /** Fills `a`'s tag, bubble, "!" and Zzz for this frame. */
  label(a: Actor, pose: Pose, v: TagView) {
    const L = a.rig.labels;
    if (a.isYou) return;
    const m = v.mate(a);
    const asks = (pose === 'wave' || pose === 'wait') && a.isLead;
    L.bang.classList.toggle('on', asks);
    L.bubble.classList.toggle('hi', asks);
    L.zzz.classList.toggle('on', pose === 'sleep');
    L.zzz.classList.toggle('still', v.reduced);
    const bubble = a.bubbleUntil > v.t ? a.bubble : '';
    L.bubble.classList.toggle('on', !!bubble);
    if (bubble && a.shownBubble !== bubble) {
      a.shownBubble = bubble;
      L.bubble.innerHTML = `<div class="b">${esc(firstWords(bubble))}</div>`;
      a.bubW = a.bubH = 0;
    }
    let html = '';
    if (a.isLead && m) {
      const v = vendor(m.runtime);
      html = `<i class="dot ${esc(m.status)}"></i><b>${esc(m.handle)}</b>${v ? `<span class="v">${v}</span>` : ''}${m.needsYou ? `<span class="need">${m.needsYou}</span>` : ''}${m.action ? `<span class="act">${esc(m.action)}</span>` : ''}`;
    } else if (m) {
      const h = m.helpers.find((x) => x.handle === a.handle);
      html = `<b>${esc(h?.name ?? a.handle)}</b>${h?.item ? `<span class="item">${esc(h.item)}</span>` : ''}`;
    }
    if (html !== a.shownTag) {
      a.shownTag = html;
      L.tag.innerHTML = html;
      a.tagW = a.tagH = 0;
    }
    L.tag.classList.toggle('hover', v.hovered === a.handle);
    L.tag.classList.toggle('near', !a.isLead && (v.camDistance < HELPER_TAGS_WITHIN || v.hovered === a.lead || a.carried));
  }

  /** Keeps name tags from covering each other. The tag that matters more (needs the owner, then live, then busy,
   *  then the nearer) keeps its place; another that would overlap is lifted just clear of it, with a leader line
   *  down to its owner. Zoomed out, idle and quiet roommates show no name unless they need the owner. */
  layout(everyone: readonly Actor[], camera: THREE.Camera, el: HTMLElement, view: TagView) {
    const w = el.clientWidth,
      h = el.clientHeight;
    if (!w || !h) return;
    const far = view.camDistance > NAMES_ALL_WITHIN && view.crowd > NAMES_CROWD;
    const shown = this.shown;
    shown.length = 0;
    const v = SEEN;
    for (const a of everyone) this.seeTag(a, far, v, w, h, camera, view);
    // more important first; among equals the one lower on screen, nearer the camera, keeps its place
    shown.sort((p, q) => p.rank - q.rank || q.sy - p.sy || (p.handle < q.handle ? -1 : 1));
    let n = 0;
    for (const a of shown) {
      const x = a.sx,
        y = a.sy,
        talking = a.talking;
      // a speaking roommate's box takes in its bubble, which rides with the tag
      const half = Math.max(a.tagW, talking ? a.bubW : 0) / 2;
      const x0 = x - half,
        x1 = x + half,
        y0 = talking ? Math.min(y - a.tagH / 2, y - BUBBLE_RISE - a.bubH - BUBBLE_PAD) : y - a.tagH / 2,
        y1 = y + a.tagH / 2;
      let lift = 0;
      for (let tries = 0; tries < 8; tries++) {
        let hit: Placed | null = null;
        for (let i = 0; i < n; i++) {
          const o = this.placed[i];
          if (x0 < o.x1 && x1 > o.x0 && y0 - lift < o.y1 && y1 - lift > o.y0) {
            hit = o;
            break;
          }
        }
        if (!hit) break;
        lift = y1 - hit.y0 + TAG_GAP;
      }
      const slot = this.placed[n] ?? (this.placed[n] = { x0: 0, x1: 0, y0: 0, y1: 0 });
      slot.x0 = x0;
      slot.x1 = x1;
      slot.y0 = y0 - lift;
      slot.y1 = y1 - lift;
      n++;
      // a tag jumps clear at once and settles back gently, so two tags never cover each other even for a frame
      a.tagLift = view.reduced || lift > a.tagLift ? lift : a.tagLift + (lift - a.tagLift) * 0.25;
      if (Math.abs(a.tagLift - lift) < 0.5) a.tagLift = lift;
      this.liftLabels(a, a.tagLift);
    }
    for (const a of everyone) if (a.tagLift && !shown.includes(a)) this.liftLabels(a, (a.tagLift = 0));
  }

  /** Where `a`'s tag is on screen this frame, if it shows: it joins `shown`. */
  private seeTag(a: Actor, far: boolean, v: THREE.Vector3, w: number, h: number, camera: THREE.Camera, view: TagView) {
    const L = a.rig.labels;
    const m = a.isLead ? view.mate(a) : undefined;
    const hushed = !!m && far && !m.needsYou && (m.status === 'idle' || m.status === 'quiet') && view.hovered !== a.handle && !a.carried && a.bubbleUntil <= view.t;
    L.tag.classList.toggle('hushed', hushed);
    const visible = a.isYou || (a.isLead ? !hushed : L.tag.classList.contains('near'));
    if (!visible || a.opacity < 0.05 || !a.rig.root.visible) return;
    L.objects[0].getWorldPosition(v).project(camera);
    if (v.z > 1 || Math.abs(v.x) > 1.1 || Math.abs(v.y) > 1.1) return;
    if (!a.tagW) {
      a.tagW = L.tag.offsetWidth;
      a.tagH = L.tag.offsetHeight;
    }
    a.talking = a.bubbleUntil > view.t && L.bubble.classList.contains('on');
    if (a.talking && !a.bubW) {
      const b = L.bubble.firstElementChild as HTMLElement | null;
      a.bubW = b?.offsetWidth ?? 0;
      a.bubH = b?.offsetHeight ?? 0;
    }
    a.rank = a.isYou || m?.needsYou ? 0 : m?.status === 'live' ? 1 : m?.status === 'busy' ? 2 : a.isLead ? 3 : 4;
    a.sx = ((v.x + 1) / 2) * w;
    a.sy = ((1 - v.y) / 2) * h;
    this.shown.push(a);
  }

  private liftLabels(a: Actor, lift: number) {
    const L = a.rig.labels,
      y = lift ? `0 ${-Math.round(lift)}px` : '';
    if (L.tag.style.translate === y) return;
    for (const e of [L.tag, L.bubble, L.bang, L.zzz]) e.style.translate = y;
    L.tag.style.setProperty('--lead', `${Math.round(lift)}px`);
    L.tag.classList.toggle('lifted', lift > 1);
  }
}
