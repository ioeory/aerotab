// Stable theme IDs and terminal palettes. UI-only tokens are deliberately
// separate so appearance previews never mutate a terminal's ANSI palette.

export interface Theme {
  name: string;
  label: string;
  bg: string;
  panel: string;
  panel2: string;
  bgSoft?: string;
  surfaceRaised?: string;
  fg: string;
  fgMuted: string;
  border: string;
  borderSoft: string;
  accent: string;
  danger: string;
  /** xterm ansi (black..white, brightBlack..brightWhite). */
  ansi: string[];
}

export const TOKYO_NIGHT: Theme = {
  name: 'tokyo-night',
  label: 'Obsidian Slate',
  bg: '#15181e',
  panel: '#1b1f27',
  panel2: '#232833',
  surfaceRaised: '#292f3c',
  fg: '#dce1ea',
  fgMuted: '#96a1b5',
  border: '#363e4d',
  borderSoft: '#282f3c',
  accent: '#7ea6f4',
  danger: '#ed94a0',
  ansi: [
    '#1b1f27', '#ed94a0', '#8dd19b', '#e2bd7e',
    '#7ea6f4', '#c4a6f0', '#79c9d4', '#cbd2e0',
    '#6b768a', '#f4acb6', '#a4e0b1', '#eed098',
    '#9abdfa', '#d5bef7', '#95dbe4', '#e6ebf4',
  ],
};

export const SOLARIZED_DARK: Theme = {
  name: 'solarized-dark',
  label: 'Deep teal',
  bg: '#131f21',
  panel: '#192729',
  panel2: '#213134',
  surfaceRaised: '#283b3e',
  fg: '#d9e6e4',
  fgMuted: '#99b2af',
  border: '#384e51',
  borderSoft: '#283b3e',
  accent: '#6fbdb8',
  danger: '#e88f96',
  ansi: [
    '#192729', '#e88f96', '#92c98e', '#dfc17d',
    '#78b8e0', '#c4a2d9', '#6fbdb8', '#cadad7',
    '#6f8784', '#f2a8ae', '#a9daa6', '#edd498',
    '#94caec', '#d6b9e6', '#8cd2cd', '#e8f1f0',
  ],
};

export const GRUVBOX_DARK: Theme = {
  name: 'gruvbox-dark',
  label: 'Ink Espresso',
  bg: '#181715',
  panel: '#201e1b',
  panel2: '#282522',
  surfaceRaised: '#302d29',
  fg: '#e5e0d5',
  fgMuted: '#a69f92',
  border: '#3f3a34',
  borderSoft: '#302c27',
  accent: '#6ab0c7',
  danger: '#e88f88',
  ansi: [
    '#201e1b', '#e88f88', '#98c98a', '#dfb976',
    '#6ab0c7', '#c4a2d4', '#78c4b8', '#cfc9bc',
    '#7d776c', '#f2a69f', '#aed8a1', '#ecd090',
    '#86c4d8', '#d6b8e3', '#92d6cb', '#ece7dc',
  ],
};

export const ONE_LIGHT: Theme = {
  name: 'one-light',
  label: 'Warm Paper',
  bg: '#fcfaf4',
  panel: '#f3efe6',
  panel2: '#e9e3d7',
  fg: '#24211d',
  fgMuted: '#5c554b',
  border: '#d6cfc1',
  borderSoft: '#e4dfd3',
  accent: '#1e6278',
  danger: '#a83232',
  ansi: [
    '#24211d', '#af3029', '#3c6e2f', '#8c5d0b',
    '#1e6278', '#7d438a', '#1e6e68', '#6d675d',
    '#7a7469', '#c23830', '#457d36', '#9e690d',
    '#2d768f', '#8f4d9e', '#248079', '#1b1917',
  ],
};

export const TERMORA_DARK: Theme = {
  name: 'termora-dark',
  label: 'Carbon Studio',
  bg: '#161618',
  panel: '#1d1d20',
  panel2: '#252529',
  bgSoft: '#19191c',
  surfaceRaised: '#2d2d32',
  fg: '#e2e2e6',
  fgMuted: '#9c9ca6',
  border: '#3d3d44',
  borderSoft: '#2e2e34',
  accent: '#7ea8f8',
  danger: '#ee95a1',
  ansi: [
    '#1d1d20', '#ee95a1', '#8fd29d', '#e4bf7c',
    '#7ea8f8', '#c4a6f0', '#7acbd5', '#d0d0d6',
    '#74747e', '#f5aeb8', '#a6e0b3', '#efd096',
    '#9bc0ff', '#d5bef7', '#96dde5', '#e8e8ec',
  ],
};

export const TERMORA_LIGHT: Theme = {
  name: 'termora-light',
  label: 'Alabaster',
  bg: '#fbfbfa',
  panel: '#f2f2ef',
  panel2: '#e8e8e4',
  bgSoft: '#f5f5f3',
  surfaceRaised: '#ffffff',
  fg: '#1f2328',
  fgMuted: '#57606a',
  border: '#d4d4ce',
  borderSoft: '#e2e2dd',
  accent: '#1d56b8',
  danger: '#b42a3b',
  ansi: [
    '#1f2328', '#b8303e', '#226c3d', '#8a580c',
    '#1d56b8', '#743da8', '#156a78', '#6a6c72',
    '#6f7177', '#c93444', '#287b46', '#9c630e',
    '#2563c9', '#864ac0', '#197b8b', '#141518',
  ],
};

// Original AeroTab surface families. All values are low-glare / low-halation
// with hue-matched borders and properly stepped raised surfaces.
const ORIGINAL_UI: Array<[string, string, UiPalette]> = [
  ['ink', 'Ink', { label: 'Ink', mode: 'dark', bg: '#12161d', panel: '#181d26', panel2: '#202632', raised: '#272e3d', fg: '#dce2ee', muted: '#95a0b5', border: '#353f52', accent: '#85b0f8' }],
  ['aubergine', 'Aubergine', { label: 'Aubergine', mode: 'dark', bg: '#1b161f', panel: '#231d28', panel2: '#2c2533', raised: '#342c3c', fg: '#e4dce8', muted: '#aba0b3', border: '#473d52', accent: '#c69be8' }],
  ['forest', 'Pine Dusk', { label: 'Pine Dusk', mode: 'dark', bg: '#1b211f', panel: '#222926', panel2: '#2a332f', raised: '#323c38', fg: '#dde5dc', muted: '#9db0a3', border: '#414f49', accent: '#83c092' }],
  ['copper', 'Copper', { label: 'Copper', mode: 'dark', bg: '#1d1714', panel: '#251e1a', panel2: '#2e2621', raised: '#372e28', fg: '#e8dfd8', muted: '#afa299', border: '#4c3f37', accent: '#e0a376' }],
  ['ocean', 'Ocean', { label: 'Ocean', mode: 'dark', bg: '#121b22', panel: '#18232c', panel2: '#202d38', raised: '#273643', fg: '#dae4ed', muted: '#95a8b8', border: '#364857', accent: '#78bbe8' }],
  ['rosewood', 'Rosewood', { label: 'Rosewood', mode: 'dark', bg: '#1e161a', panel: '#261d22', panel2: '#30252b', raised: '#382c33', fg: '#e9dfe4', muted: '#b3a1aa', border: '#4d3d45', accent: '#e09ab5' }],
  ['olive', 'Olive', { label: 'Olive', mode: 'dark', bg: '#191b14', panel: '#21241b', panel2: '#2a2d22', raised: '#32362a', fg: '#e2e5da', muted: '#a5aa98', border: '#444939', accent: '#b9ca7e' }],
  ['ultraviolet', 'Macchiato Calm', { label: 'Macchiato Calm', mode: 'dark', bg: '#181926', panel: '#1e2030', panel2: '#26293d', raised: '#2e3248', fg: '#d9e0f5', muted: '#9aa3c2', border: '#3d425c', accent: '#8aadf4' }],
  ['carbon', 'Carbon', { label: 'Carbon', mode: 'dark', bg: '#121213', panel: '#19191b', panel2: '#222225', raised: '#2a2a2e', fg: '#e0e0e3', muted: '#9a9aa2', border: '#3a3a40', accent: '#c4c6cc' }],
  ['lagoon', 'Lagoon', { label: 'Lagoon', mode: 'dark', bg: '#111d1e', panel: '#172628', panel2: '#1f3033', raised: '#263a3d', fg: '#d8e7e7', muted: '#93abac', border: '#354d4f', accent: '#73c7c2' }],
  ['parchment', 'Parchment', { label: 'Parchment', mode: 'light', bg: '#fbf8f0', panel: '#f2ede1', panel2: '#e7e0d0', raised: '#fffdf7', fg: '#26221b', muted: '#5c5447', border: '#d4ccb9', accent: '#6e4e1c' }],
  ['glacier', 'Nordic Mist', { label: 'Nordic Mist', mode: 'light', bg: '#fafbfd', panel: '#f1f4f8', panel2: '#e6ebf2', raised: '#ffffff', fg: '#1c2430', muted: '#525f72', border: '#cfd7e3', accent: '#2155ad' }],
  ['sakura', 'Blush Paper', { label: 'Blush Paper', mode: 'light', bg: '#fcf9fa', panel: '#f4eef0', panel2: '#ebe2e5', raised: '#fffdfe', fg: '#2a2024', muted: '#605157', border: '#d9ccd1', accent: '#8c3a5a' }],
  ['mint', 'Sage Paper', { label: 'Sage Paper', mode: 'light', bg: '#fafcf9', panel: '#f0f4ee', panel2: '#e4ebe2', raised: '#ffffff', fg: '#1e2921', muted: '#4d5d51', border: '#ccd6ca', accent: '#21634a' }],
  ['lavender', 'Latte Soft', { label: 'Latte Soft', mode: 'light', bg: '#fafbfe', panel: '#f1f2f8', panel2: '#e6e8f2', raised: '#ffffff', fg: '#24283b', muted: '#555b73', border: '#d0d4e2', accent: '#2e54bd' }],
  ['sandstone', 'Sandstone', { label: 'Sandstone', mode: 'light', bg: '#fcf9f6', panel: '#f3ede7', panel2: '#e9e0d8', raised: '#fffdfb', fg: '#29221d', muted: '#5e544c', border: '#d7ccc2', accent: '#7e4726' }],
  ['porcelain', 'Porcelain', { label: 'Porcelain', mode: 'light', bg: '#fafafa', panel: '#f1f1f1', panel2: '#e7e7e7', raised: '#ffffff', fg: '#1f2023', muted: '#57595e', border: '#d4d4d4', accent: '#3f434c' }],
  ['seafoam', 'Seafoam Mist', { label: 'Seafoam Mist', mode: 'light', bg: '#f9fcfb', panel: '#eff4f3', panel2: '#e3ecea', raised: '#ffffff', fg: '#1c2928', muted: '#4b5d5b', border: '#c9d7d4', accent: '#1b665f' }],
];

export const BUILTIN_THEMES: Theme[] = [
  TERMORA_DARK,
  TOKYO_NIGHT,
  SOLARIZED_DARK,
  GRUVBOX_DARK,
  ONE_LIGHT,
  TERMORA_LIGHT,
];

export type ThemeMode = 'dark' | 'light';

export interface UiPalette {
  label: string;
  mode: ThemeMode;
  bg: string;
  panel: string;
  panel2: string;
  raised: string;
  fg: string;
  muted: string;
  border: string;
  accent: string;
}

export const FEATURED_LIGHT_PALETTES = ['termora-light', 'glacier', 'one-light', 'lavender', 'mint'] as const;
export const FEATURED_DARK_PALETTES = ['termora-dark', 'tokyo-night', 'gruvbox-dark', 'ultraviolet', 'forest'] as const;

/** Original surfaces plus the six persisted compatibility IDs. */
export const UI_PALETTES: Record<string, UiPalette> = {
  'termora-dark': { label: 'Carbon Studio', mode: 'dark', bg: '#161618', panel: '#1d1d20', panel2: '#252529', raised: '#2d2d32', fg: '#e2e2e6', muted: '#9c9ca6', border: '#3d3d44', accent: '#7ea8f8' },
  'tokyo-night': { label: 'Obsidian Slate', mode: 'dark', bg: '#15181e', panel: '#1b1f27', panel2: '#232833', raised: '#292f3c', fg: '#dce1ea', muted: '#96a1b5', border: '#363e4d', accent: '#7ea6f4' },
  'solarized-dark': { label: 'Deep teal', mode: 'dark', bg: '#131f21', panel: '#192729', panel2: '#213134', raised: '#283b3e', fg: '#d9e6e4', muted: '#99b2af', border: '#384e51', accent: '#6fbdb8' },
  'gruvbox-dark': { label: 'Ink Espresso', mode: 'dark', bg: '#181715', panel: '#201e1b', panel2: '#282522', raised: '#302d29', fg: '#e5e0d5', muted: '#a69f92', border: '#3f3a34', accent: '#6ab0c7' },
  'one-light': { label: 'Warm Paper', mode: 'light', bg: '#fcfaf4', panel: '#f3efe6', panel2: '#e9e3d7', raised: '#fffef9', fg: '#24211d', muted: '#5c554b', border: '#d6cfc1', accent: '#1e6278' },
  'termora-light': { label: 'Alabaster', mode: 'light', bg: '#fbfbfa', panel: '#f2f2ef', panel2: '#e8e8e4', raised: '#ffffff', fg: '#1f2328', muted: '#57606a', border: '#d4d4ce', accent: '#1d56b8' },
};

for (const [name, label, palette] of ORIGINAL_UI) {
  const light = palette.mode === 'light';
  UI_PALETTES[name] = palette;
  BUILTIN_THEMES.push({
    name,
    label,
    bg: palette.bg,
    panel: palette.panel,
    panel2: palette.panel2,
    surfaceRaised: palette.raised,
    fg: palette.fg,
    fgMuted: palette.muted,
    border: palette.border,
    borderSoft: mix(palette.border, palette.panel, light ? 0.48 : 0.50),
    accent: palette.accent,
    danger: light ? '#b42a3b' : '#ee95a1',
    ansi: light
      ? ['#232428','#b8303e','#226c3d','#8a580c','#1e54b3','#743da8','#156a78','#6a6c72','#6f7177','#c93444','#287b46','#9c630e','#2563c9','#864ac0','#197b8b','#141518']
      : ['#1d1d20','#ee95a1','#8fd29d','#e4bf7c','#7ea8f8','#c4a6f0','#7acbd5','#d0d0d6','#74747e','#f5aeb8','#a6e0b3','#efd096','#9bc0ff','#d5bef7','#96dde5','#e8e8ec'],
  });
}

export function themeMode(theme: Theme): ThemeMode {
  return UI_PALETTES[theme.name]?.mode ?? (contrastRatio(theme.bg, '#ffffff') < 4.5 ? 'light' : 'dark');
}

function rgb(hex: string): number[] {
  return [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16));
}

export function contrastRatio(a: string, b: string): number {
  const luminance = (hex: string) => rgb(hex).map(v => {
    const c = v / 255;
    return c <= 0.04045 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4;
  }).reduce((sum, c, i) => sum + c * ([0.2126, 0.7152, 0.0722][i] ?? 0), 0);
  const x = luminance(a);
  const y = luminance(b);
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05);
}

export function normalizeAccent(value: unknown): string | null {
  if (typeof value !== 'string') return null;
  if (/^#[0-9a-f]{6}$/i.test(value)) return value.toLowerCase();
  if (/^#[0-9a-f]{3}$/i.test(value)) return '#' + [...value.slice(1)].map(c => c + c).join('').toLowerCase();
  return null;
}

function mix(a: string, b: string, ratio: number): string {
  const other = rgb(b);
  return '#' + rgb(a).map((c, i) => Math.round(c * ratio + (other[i] ?? 0) * (1 - ratio)).toString(16).padStart(2, '0')).join('');
}

export function themeTokens(theme: Theme, accentOverride?: string | null): Record<string, string> {
  const p = UI_PALETTES[theme.name] ?? {
    label: theme.label, mode: themeMode(theme), bg: theme.bg, panel: theme.panel,
    panel2: theme.panel2, raised: theme.surfaceRaised ?? theme.panel2,
    fg: theme.fg, muted: theme.fgMuted, border: theme.border, accent: theme.accent,
  };
  const light = p.mode === 'light';
  const accent = normalizeAccent(accentOverride) ?? p.accent;
  const accentFg = contrastRatio(accent, '#ffffff') >= contrastRatio(accent, '#17191c') ? '#ffffff' : '#17191c';
  // A white accent on a light palette still needs a visible focus/label colour.
  const accentText = contrastRatio(accent, p.panel2) >= 4.5 ? accent : p.accent;
  return {
    bg: p.bg, panel: p.panel, 'panel-2': p.panel2, 'bg-soft': mix(p.panel, p.bg, 0.5),
    'surface-raised': p.raised, fg: p.fg, 'fg-muted': p.muted, 'fg-subtle': mix(p.muted, p.panel, 0.84),
    border: p.border, 'border-soft': mix(p.border, p.panel, light ? 0.52 : 0.50),
    accent, 'accent-fg': accentFg, 'accent-text': accentText,
    'accent-soft': mix(accentText, p.panel, light ? 0.10 : 0.16),
    'surface-hover': mix(p.fg, p.panel, light ? 0.045 : 0.07),
    'surface-selected': mix(accentText, p.panel, light ? 0.10 : 0.20),
    'focus-ring': accentText,
    'fg-disabled': mix(p.muted, p.panel, 0.68),
    'surface-disabled': p.panel2,
    success: light ? '#1f6a3b' : '#8fd29d', warning: light ? '#8a5210' : '#e4bf7c',
    danger: light ? '#b42a3b' : '#ee95a1', info: light ? '#1e54b3' : '#7ea8f8',
    'danger-soft': mix(light ? '#b42a3b' : '#ee95a1', p.panel, 0.12),
    'scrollbar-thumb': p.border, 'scrollbar-hover': p.muted, overlay: light ? '#17202a52' : '#0000008c',
  };
}

/** Paints UI chrome only; never sends terminal configuration or ANSI updates. */
export function applyTheme(theme: Theme, accentOverride?: string | null) {
  if (typeof document === 'undefined') return;
  const r = document.documentElement;
  for (const [key, value] of Object.entries(themeTokens(theme, accentOverride))) {
    r.style.setProperty(`--color-${key}`, value);
  }
  const mode = themeMode(theme);
  r.style.colorScheme = mode;
  r.dataset.theme = theme.name;
  r.dataset.themeMode = mode;
  if (typeof document.dispatchEvent === 'function' && typeof CustomEvent === 'function') {
    document.dispatchEvent(new CustomEvent('aerotab:appearance-changed', { detail: { theme: theme.name, mode } }));
  }
  const win = (globalThis as { window?: { __TAURI__?: { core?: { invoke?: (cmd: string, args: Record<string, unknown>) => unknown }; invoke?: (cmd: string, args: Record<string, unknown>) => unknown }; __TAURI_INTERNALS__?: { invoke?: (cmd: string, args: Record<string, unknown>) => unknown } } }).window;
  const invoke = win?.__TAURI__?.core?.invoke ?? win?.__TAURI__?.invoke ?? win?.__TAURI_INTERNALS__?.invoke;
  if (typeof invoke === 'function') {
    Promise.resolve(invoke('set_window_theme', { mode })).catch(() => {});
  }
}

export function xtermPalette(theme: Theme) {
  return {
    background: theme.bg,
    foreground: theme.fg,
    cursor: theme.accent,
    cursorAccent: theme.bg,
    selectionBackground: theme.accent + '55',
    black: theme.ansi[0],
    red: theme.ansi[1],
    green: theme.ansi[2],
    yellow: theme.ansi[3],
    blue: theme.ansi[4],
    magenta: theme.ansi[5],
    cyan: theme.ansi[6],
    white: theme.ansi[7],
    brightBlack: theme.ansi[8],
    brightRed: theme.ansi[9],
    brightGreen: theme.ansi[10],
    brightYellow: theme.ansi[11],
    brightBlue: theme.ansi[12],
    brightMagenta: theme.ansi[13],
    brightCyan: theme.ansi[14],
    brightWhite: theme.ansi[15],
  };
}
