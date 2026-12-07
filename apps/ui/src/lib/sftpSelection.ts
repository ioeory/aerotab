export interface MarqueeRect {
  left: number;
  top: number;
  right: number;
  bottom: number;
}

export interface MarqueeOverlayBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

export function normalizeMarqueeRect(startX: number, startY: number, curX: number, curY: number): MarqueeRect {
  return {
    left: Math.min(startX, curX),
    top: Math.min(startY, curY),
    right: Math.max(startX, curX),
    bottom: Math.max(startY, curY),
  };
}

export function rectsIntersect(a: MarqueeRect, b: MarqueeRect): boolean {
  return a.left <= b.right && a.right >= b.left && a.top <= b.bottom && a.bottom >= b.top;
}

export function applyMarqueeSelection(
  rowNames: string[],
  rowRects: MarqueeRect[],
  box: MarqueeRect,
  additive: boolean,
  baseSelected: ReadonlySet<string>,
): Set<string> {
  const hit: string[] = [];
  const count = Math.min(rowNames.length, rowRects.length);
  for (let i = 0; i < count; i += 1) {
    if (rectsIntersect(rowRects[i]!, box)) {
      hit.push(rowNames[i]!);
    }
  }
  if (!additive) {
    return new Set(hit);
  }
  const next = new Set(baseSelected);
  for (const name of hit) next.add(name);
  return next;
}

export function canStartMarqueeFromTarget(target: EventTarget | null): boolean {
  const el = target instanceof Element ? target : null;
  if (!el) return false;
  if (el.closest('button, input, a, select, textarea, thead, [data-sftp-drag-handle]')) {
    return false;
  }
  return true;
}

export interface MarqueeDragHooks {
  getContainer: () => HTMLElement | null;
  rowSelector: string;
  getRowName: (row: HTMLElement) => string | undefined;
  getSelected: () => ReadonlySet<string>;
  onSelection: (next: Set<string>, lastHit: string | null) => void;
  onBoxChange: (box: MarqueeOverlayBox | null) => void;
}

export interface MarqueeDragController {
  onMouseDown: (ev: MouseEvent) => void;
  consumeSuppressClick: () => boolean;
  destroy: () => void;
}

/** Coordinates left-drag marquee selection on a scrollable file list without colliding with filename drags. */
export function createMarqueeDragController(hooks: MarqueeDragHooks): MarqueeDragController {
  let suppressNextClick = false;
  let cleanupMoveUp: (() => void) | null = null;

  function onMouseDown(ev: MouseEvent) {
    if (ev.button !== 0 || !canStartMarqueeFromTarget(ev.target)) return;
    const container = hooks.getContainer();
    if (!container) return;

    const startX = ev.clientX;
    const startY = ev.clientY;
    const additive = ev.ctrlKey || ev.metaKey || ev.shiftKey;
    const baseSelected = new Set(hooks.getSelected());
    let active = false;

    const onMove = (moveEv: MouseEvent) => {
      const dx = moveEv.clientX - startX;
      const dy = moveEv.clientY - startY;
      if (!active && Math.hypot(dx, dy) < 5) return;
      if (!active) {
        active = true;
        suppressNextClick = true;
      }
      const viewBox = normalizeMarqueeRect(startX, startY, moveEv.clientX, moveEv.clientY);
      const contRect = container.getBoundingClientRect();
      hooks.onBoxChange({
        left: Math.max(0, viewBox.left - contRect.left + container.scrollLeft),
        top: Math.max(0, viewBox.top - contRect.top + container.scrollTop),
        width: Math.max(1, viewBox.right - viewBox.left),
        height: Math.max(1, viewBox.bottom - viewBox.top),
      });

      const rows = Array.from(container.querySelectorAll<HTMLElement>(hooks.rowSelector));
      const names: string[] = [];
      const rects: MarqueeRect[] = [];
      for (const row of rows) {
        const name = hooks.getRowName(row);
        if (!name) continue;
        const r = row.getBoundingClientRect();
        names.push(name);
        rects.push({ left: r.left, top: r.top, right: r.right, bottom: r.bottom });
      }
      const next = applyMarqueeSelection(names, rects, viewBox, additive, baseSelected);
      let lastHit: string | null = null;
      for (const name of next) lastHit = name;
      hooks.onSelection(next, lastHit);
    };

    const stop = () => {
      hooks.onBoxChange(null);
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', stop);
      cleanupMoveUp = null;
      if (active) {
        window.setTimeout(() => { suppressNextClick = false; }, 0);
      }
    };

    cleanupMoveUp?.();
    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', stop);
    cleanupMoveUp = stop;
  }

  return {
    onMouseDown,
    consumeSuppressClick: () => {
      if (!suppressNextClick) return false;
      suppressNextClick = false;
      return true;
    },
    destroy: () => cleanupMoveUp?.(),
  };
}
