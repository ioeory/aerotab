/**
 * Force OS keyboard focus into the Tauri WebView, stealing it from any native
 * child HWND. DOM element.focus() alone is not enough under native-gpu.
 */

// @ts-ignore -- explicit extension supports Node strip-types regression tests.
import { invokeTauri } from './tauriBridge.ts';

export async function focusWebviewDesktop(): Promise<void> {
  const pending = invokeTauri<void>('desktop_focus_webview');
  if (!pending) return;
  try {
    await pending;
  } catch {
    // Non-Windows / older shells: DOM focus still runs after this helper.
  }
}

/**
 * Best-effort focus-chain diagnostics. Fire-and-forget: the Rust side only
 * records when AEROTAB_FOCUS_GUARD_LOG is set, so this is near-free in
 * normal operation (one env-gated IPC per call site, none in production
 * unless explicitly enabled for a live debug session).
 */
export function focusTrace(line: string): void {
  try {
    void invokeTauri<void>('desktop_focus_trace', { line })?.catch(() => {});
  } catch {
    /* ignore */
  }
}
