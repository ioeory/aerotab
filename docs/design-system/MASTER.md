# AeroTab Design System (MASTER)

> **Direction:** High-Density Pro IDE (Linear / Warp / Ghostty aesthetic)  
> **Rule:** Page-specific overrides live in `docs/design-system/pages/[page].md` if present.

**Project:** AeroTab  
**Category:** Developer terminal / SSH IDE desktop client  
**Visual baseline:** Crisp, layered chrome (`bg` → `bg-soft` → `panel` → `panel-2` → `surface-raised`) across all 24 built-in dark & light themes; xterm ANSI colors remain strictly isolated in `theme.ts` / `TerminalPane.svelte`.

---

## Pattern & Density

- **Layout:** Maximized terminal canvas with slim navigation rail, compact tab bar, split pane tree, dockable workbench panels, and unified resource workspaces.
- **Density:** Pro IDE 13–14px UI typography (`--text-compact: 13px`, `--text-ui: 14px`, minimum readable floor `--text-meta: 12px`). Standard desktop controls `min-height: 32px`; compact icon buttons `min-height: 26–28px` (≥24px WCAG 2.5.8); coarse pointer devices bump controls to `40px`.
- **Depth:** Subtle hairline borders (`--color-border-soft` / `--color-border`) and restrained elevation (`--shadow-sm`, `--shadow-panel`, `--shadow-lg`), avoiding gratuitous glassmorphism.

## Style & Motion

- **Themes:** 24 semantic palettes (dark + light) generated via `apps/ui/src/lib/theme.ts`; all palettes pass WCAG AAA body contrast (≥7:1) and AA secondary contrast (≥4.5:1).
- **Motion:** Fast micro-interactions (`--duration-fast: 120ms`, `--duration-base: 180ms`, `--ease-out: cubic-bezier(0.16, 1, 0.3, 1)`), subtle `:active` press scale (`0.98`), top-layer `@starting-style` + `transition-behavior: allow-discrete` for native `<dialog>`, and full `prefers-reduced-motion` compliance.
- **Icons:** Lucide SVG icons exclusively across shell, tabs, settings, AI, and workspaces (no emoji or raw Unicode glyphs as structural chrome icons).
- **Color Scheme & Forms:** `:root` declares `color-scheme: dark light` and `accent-color: var(--color-accent)` so native checkboxes, radios, sliders, and scrollbars match the active theme.
- **Forced Colors:** `@media (forced-colors: active)` provides explicit `Highlight` / `CanvasText` outlines and borders so focus rings never vanish when `box-shadow` is stripped.

## Semantic Color Tokens (`apps/ui/src/app.css` & `apps/ui/src/lib/theme.ts`)

Always reference `--color-*` tokens — **never** undefined shorthand variables (`--bg`, `--fg`, `--border`, `--accent`, `--surface`) or raw dark-mode hex colors inside components.

| Token | Role |
|-------|------|
| `--color-bg` | Primary canvas / input fill |
| `--color-bg-soft` | Recessed strip (tabbar, toolbars) |
| `--color-panel` | Main chrome panels, cards, dialogs |
| `--color-panel-2` | Secondary buttons, badges, pills |
| `--color-surface-raised` | Floating menus, popovers, elevated drawers |
| `--color-surface-hover` / `--color-surface-selected` | Interactive row states |
| `--color-border-soft` / `--color-border` | Hairline dividers / active control borders |
| `--color-fg` / `--color-fg-muted` / `--color-fg-disabled` | Primary / secondary / disabled text |
| `--color-accent` / `--color-accent-fg` / `--color-accent-text` / `--color-accent-soft` | Theme accent family |
| `--color-success` / `--color-warning` / `--color-danger` / `--color-info` | Semantic status |

## Z-Index Scale

| Token | Value | Layer |
|-------|-------|-------|
| `--z-dock` | `20` | Docked workbench panels |
| `--z-float` | `45` | Floating workbench panels / mobile nav |
| `--z-modal` | `50` | Settings & standard modals |
| `--z-palette` | `60` | Command palette / detail drawers |
| `--z-drawer` | `65` | Secondary overlays / pickers |
| `--z-wizard` | `71` | High-priority import wizard |
| `--z-menu` | `120` | Context menus & popovers |
| `--z-tooltip` | `130` | Tooltips |
| `--z-dialog` | `200` | Native `<dialog>` top layer |

## Shared Component Primitives

- **Controls:** `.btn`, `.btn-primary`, `.btn-secondary`, `.btn-ghost`, `.btn-danger`, `.input`, `.select`, `.kbd`, `.toolbtn`
- **Surfaces:** `.panel`, `.surface-raised`, `.list-item`, `.list-item-active`, `.shell-nav-item`
- **Workspaces:** `.ws-shell`, `.ws-header`, `.ws-toolbar`, `.ws-card`, `.ws-banner`, `.ws-empty`, `.ws-badge`

## Pre-Delivery Checklist

- [ ] All components use `--color-*` tokens (0 undefined CSS vars, 0 raw theme hexes)
- [ ] Lucide icons only in shell & workspace chrome (0 emojis)
- [ ] Minimum readable UI text ≥ 12px (`--text-meta`), tabular-nums on metrics
- [ ] Visible `:focus-visible` + `@media (forced-colors: active)` outlines
- [ ] `prefers-reduced-motion` honored; native `<dialog>` scroll containment enabled
- [ ] All 24 theme contrast tests, UI regression tests, `svelte-check`, and `vite build` pass
