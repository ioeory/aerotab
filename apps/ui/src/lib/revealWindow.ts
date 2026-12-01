/** Show the Tauri main window after the first UI frame (startup is `visible: false`). */

// @ts-ignore -- explicit extension supports Node strip-types regression tests.
import { invokeTauri } from './tauriBridge.ts';

type TauriWindow = { show: () => Promise<void> };

export function revealMainWindow(): void {
  const shown = invokeTauri<void>('show_main_window');
  if (shown) {
    void shown;
    return;
  }
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  const w = window as any;
  const getWin = w.__TAURI__?.webviewWindow?.getCurrentWebviewWindow;
  if (typeof getWin === 'function') {
    void (getWin() as TauriWindow).show();
  }
}
