/** Show the Tauri main window after the first UI frame (startup is `visible: false`). */

import { invokeTauri } from './tauriBridge';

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
