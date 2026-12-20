/** Window-local terminal-only preview. null means use persisted settings; '' means follow UI. */
export interface TerminalColorSchemePrefs {
  autoSwitchByMode: boolean;
  darkScheme: string;
  lightScheme: string;
}

export interface TerminalPaletteDraftState {
  scheme: string;
  prefs: TerminalColorSchemePrefs;
}

let preview: string | null = null;
let prefsPreview: TerminalColorSchemePrefs | null = null;

function dispatchPreviewEvent(): void {
  if (typeof document !== 'undefined') document.dispatchEvent(new CustomEvent('aerotab:terminal-palette-preview'));
}

export function normalizeTerminalColorSchemePrefs(
  raw: unknown,
  _legacyScheme?: unknown,
): TerminalColorSchemePrefs {
  const obj = raw && typeof raw === 'object' ? (raw as Record<string, unknown>) : {};
  return {
    autoSwitchByMode: obj.autoSwitchByMode === true,
    darkScheme: typeof obj.darkScheme === 'string' ? obj.darkScheme : '',
    lightScheme: typeof obj.lightScheme === 'string' ? obj.lightScheme : '',
  };
}

export function setTerminalPalettePreview(value: string | null): void {
  preview = value;
  dispatchPreviewEvent();
}

export function setTerminalPalettePrefsPreview(value: TerminalColorSchemePrefs | null): void {
  prefsPreview = value ? { ...value } : null;
  dispatchPreviewEvent();
}

export function setTerminalPaletteCombinedPreview(state: TerminalPaletteDraftState | null): void {
  if (state === null) {
    preview = null;
    prefsPreview = null;
  } else if (state.prefs.autoSwitchByMode) {
    preview = null;
    prefsPreview = { ...state.prefs };
  } else {
    prefsPreview = { ...state.prefs };
    preview = state.scheme;
  }
  dispatchPreviewEvent();
}

export function resolveTerminalPaletteName(persisted: string): string { return preview ?? persisted; }

export function resolveEffectiveTerminalPaletteName(opts: {
  uiMode: 'light' | 'dark';
  persistedScheme: string;
  prefs?: TerminalColorSchemePrefs | null;
}): string {
  if (preview !== null) return preview;
  if (prefsPreview !== null) {
    if (prefsPreview.autoSwitchByMode) {
      return opts.uiMode === 'light' ? prefsPreview.lightScheme : prefsPreview.darkScheme;
    }
    return opts.persistedScheme;
  }
  if (opts.prefs?.autoSwitchByMode) {
    return opts.uiMode === 'light' ? opts.prefs.lightScheme : opts.prefs.darkScheme;
  }
  return opts.persistedScheme;
}

export function createTerminalPaletteDraft(initial: string, effects: { render: (value: string | null) => void; persist: (value: string) => Promise<unknown> }) {
  let applied = initial;
  let draft = initial;
  let pending: Promise<string> | null = null;
  return {
    preview(value: string) { draft = value; effects.render(value); return draft; },
    cancel() { draft = applied; effects.render(null); return draft; },
    apply(): Promise<string> {
      if (pending) return pending;
      const saved = draft;
      pending = Promise.resolve().then(() => effects.persist(saved)).then(() => {
        applied = saved; effects.render(null); return applied;
      }, error => { draft = applied; effects.render(applied); throw error; }).finally(() => { pending = null; });
      return pending;
    },
  };
}

function cloneDraftState(state: TerminalPaletteDraftState): TerminalPaletteDraftState {
  return { scheme: state.scheme, prefs: { ...state.prefs } };
}

export function createTerminalPalettePrefsDraft(
  initial: TerminalPaletteDraftState,
  effects: {
    render: (state: TerminalPaletteDraftState | null) => void;
    persist: (state: TerminalPaletteDraftState) => Promise<unknown>;
  },
) {
  let applied = cloneDraftState(initial);
  let draft = cloneDraftState(initial);
  let pending: Promise<TerminalPaletteDraftState> | null = null;
  return {
    preview(next: TerminalPaletteDraftState): TerminalPaletteDraftState {
      draft = cloneDraftState(next);
      effects.render(cloneDraftState(draft));
      return cloneDraftState(draft);
    },
    cancel(): TerminalPaletteDraftState {
      draft = cloneDraftState(applied);
      effects.render(null);
      return cloneDraftState(draft);
    },
    apply(): Promise<TerminalPaletteDraftState> {
      if (pending) return pending;
      const saved = cloneDraftState(draft);
      pending = Promise.resolve().then(() => effects.persist(cloneDraftState(saved))).then(() => {
        applied = cloneDraftState(saved);
        draft = cloneDraftState(saved);
        effects.render(null);
        return cloneDraftState(applied);
      }, (error) => {
        draft = cloneDraftState(applied);
        effects.render(cloneDraftState(applied));
        throw error;
      }).finally(() => { pending = null; });
      return pending;
    },
  };
}
