import { BUILTIN_PROFILE_ICONS } from './profileMeta';
import type { ProfileIcon as ProfileIconData, StoredProfile } from './types';

export type ProfileKind = 'ssh' | 'rdp' | 'vnc';

export interface VisualOverrides {
  groupColors?: Record<string, string>;
  tagColors?: Record<string, string>;
}

export interface VisualTone {
  fg: string;
  bg: string;
  border: string;
}

function cssTone(name: string): VisualTone {
  return {
    fg: `var(--tone-${name}-fg)`,
    bg: `var(--tone-${name}-bg)`,
    border: `var(--tone-${name}-border)`,
  };
}

/** Semantic icon colors — adaptive CSS role tones across light and dark themes. */
const BUILTIN_ICON_TONES: Record<(typeof BUILTIN_PROFILE_ICONS)[number], VisualTone> = {
  server: cssTone('blue'),
  database: cssTone('purple'),
  cloud: cssTone('cyan'),
  router: cssTone('orange'),
  key: cssTone('amber'),
  terminal: cssTone('green'),
  cpu: cssTone('cyan'),
  cluster: cssTone('teal'),
  desktop: cssTone('slate'),
  globe: cssTone('teal'),
  lock: cssTone('rose'),
};

/** Connection kind — quick scan for SSH vs remote desktop entries. */
export const PROFILE_KIND_TONES: Record<ProfileKind, VisualTone> = {
  ssh: cssTone('green'),
  rdp: cssTone('cyan'),
  vnc: cssTone('orange'),
};

const GROUP_TONES: VisualTone[] = [
  cssTone('blue'),
  cssTone('green'),
  cssTone('purple'),
  cssTone('cyan'),
  cssTone('orange'),
  cssTone('amber'),
  cssTone('teal'),
  cssTone('rose'),
];

const TAG_TONES: VisualTone[] = [
  cssTone('green'),
  cssTone('blue'),
  cssTone('purple'),
  cssTone('cyan'),
  cssTone('orange'),
  cssTone('amber'),
  cssTone('teal'),
  cssTone('rose'),
  cssTone('cyan'),
  cssTone('slate'),
];

const INITIAL_TONES: VisualTone[] = GROUP_TONES;

export const PRESET_VISUAL_COLORS = [
  '#2563c9',
  '#1e7a46',
  '#7b4bb7',
  '#187596',
  '#b55618',
  '#996515',
  '#177a70',
  '#c0394d',
];

const NEUTRAL_TONE: VisualTone = cssTone('neutral');

function hashString(input: string): number {
  let hash = 0;
  for (let i = 0; i < input.length; i++) {
    hash = (hash * 31 + input.charCodeAt(i)) >>> 0;
  }
  return hash;
}

function toneFromPalette(key: string, palette: VisualTone[]): VisualTone {
  if (!key.trim()) return palette[0] ?? NEUTRAL_TONE;
  return palette[hashString(key.trim().toLowerCase()) % palette.length] ?? NEUTRAL_TONE;
}

export function normalizeGroupKey(path: string): string {
  return path
    .trim()
    .replace(/\\/g, '/')
    .replace(/\/+/g, '/')
    .replace(/^\/+|\/+$/g, '')
    .toLowerCase();
}

export function normalizeTagKey(tag: string): string {
  return tag.trim().toLowerCase();
}

function parseHexColor(input: string): string | null {
  const raw = input.trim();
  const m = raw.match(/^#?([0-9a-f]{3}|[0-9a-f]{6})$/i);
  if (!m) return null;
  let hex = m[1]!;
  if (hex.length === 3) {
    hex = hex.split('').map((c) => c + c).join('');
  }
  return `#${hex.toLowerCase()}`;
}

/** Build a full tone from a single accent hex (for custom group/tag colors). */
export function toneFromColor(input: string): VisualTone {
  const fg = parseHexColor(input) ?? PRESET_VISUAL_COLORS[0] ?? '#7aa2f7';
  const r = parseInt(fg.slice(1, 3), 16);
  const g = parseInt(fg.slice(3, 5), 16);
  const b = parseInt(fg.slice(5, 7), 16);
  return {
    fg,
    bg: `rgba(${r}, ${g}, ${b}, 0.11)`,
    border: `rgba(${r}, ${g}, ${b}, 0.32)`,
  };
}

function customGroupTone(groupPath: string, overrides?: VisualOverrides): VisualTone | null {
  if (!overrides?.groupColors) return null;
  const key = normalizeGroupKey(groupPath);
  const direct = overrides.groupColors[key] ?? overrides.groupColors[groupPath.trim()];
  if (!direct) return null;
  return toneFromColor(direct);
}

function customTagTone(tag: string, overrides?: VisualOverrides): VisualTone | null {
  if (!overrides?.tagColors) return null;
  const key = normalizeTagKey(tag);
  const direct = overrides.tagColors[key] ?? overrides.tagColors[tag.trim()];
  if (!direct) return null;
  return toneFromColor(direct);
}

export function builtinIconTone(iconValue: string | undefined | null): VisualTone {
  const key = (iconValue ?? 'server').trim().toLowerCase();
  if (key in BUILTIN_ICON_TONES) {
    return BUILTIN_ICON_TONES[key as keyof typeof BUILTIN_ICON_TONES];
  }
  return BUILTIN_ICON_TONES.server;
}

export function profileKindTone(kind: ProfileKind | undefined): VisualTone {
  return kind ? PROFILE_KIND_TONES[kind] : PROFILE_KIND_TONES.ssh;
}

export function nameInitialTone(name: string): VisualTone {
  const initial = name.trim().charAt(0).toUpperCase();
  if (!initial) return NEUTRAL_TONE;
  return toneFromPalette(initial, INITIAL_TONES);
}

export function groupTone(groupPath: string, overrides?: VisualOverrides): VisualTone {
  const custom = customGroupTone(groupPath, overrides);
  if (custom) return custom;
  const key = normalizeGroupKey(groupPath);
  if (!key) return NEUTRAL_TONE;
  return toneFromPalette(groupPath, GROUP_TONES);
}

export function tagTone(tag: string, overrides?: VisualOverrides): VisualTone {
  const custom = customTagTone(tag, overrides);
  if (custom) return custom;
  return toneFromPalette(tag, TAG_TONES);
}

export function resolveProfileIconTone(
  icon: ProfileIconData | null | undefined,
  name: string,
  kind?: ProfileKind,
): VisualTone {
  const value = (icon?.value ?? '').trim();
  const normalized = value.toLowerCase();

  if (icon?.kind === 'emoji' && value) {
    return NEUTRAL_TONE;
  }
  if ((icon?.kind === 'file' || icon?.kind === 'data' || icon?.kind === 'remote' || icon?.kind === 'selfhst') && value) {
    return NEUTRAL_TONE;
  }
  if (icon?.kind === 'builtin' || BUILTIN_PROFILE_ICONS.includes(normalized as (typeof BUILTIN_PROFILE_ICONS)[number])) {
    return builtinIconTone(normalized || 'server');
  }
  if (normalized && normalized !== 'server') {
    return builtinIconTone(normalized);
  }
  if (kind && kind !== 'ssh') {
    return profileKindTone(kind);
  }
  if (!value && name.trim()) {
    return nameInitialTone(name);
  }
  return builtinIconTone('server');
}

export function visualStyle(tone: VisualTone): string {
  return `--profile-tone-fg:${tone.fg};--profile-tone-bg:${tone.bg};--profile-tone-border:${tone.border};`;
}

export function profileIconStyle(
  icon: ProfileIconData | null | undefined,
  name: string,
  kind?: ProfileKind,
): string {
  return visualStyle(resolveProfileIconTone(icon, name, kind));
}

export function tagStyle(tag: string, overrides?: VisualOverrides): string {
  return visualStyle(tagTone(tag, overrides));
}

export function groupStyle(groupPath: string, overrides?: VisualOverrides): string {
  return visualStyle(groupTone(groupPath, overrides));
}

export function profileKindLabel(kind: ProfileKind): string {
  return kind.toUpperCase();
}

export function storedProfileKind(profile: StoredProfile): ProfileKind {
  return profile.kind;
}
