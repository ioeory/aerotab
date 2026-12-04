/** One settings reader/renderer transition per pane. Notifications during an await
 * are coalesced, and a superseded settings read never starts a transition. */
export function createTerminalSettingsReload<T>(options: {
  load: () => Promise<T>;
  apply: (settings: T) => Promise<void>;
}) {
  let revision = 0;
  let disposed = false;
  let running: Promise<void> | null = null;

  async function drain() {
    let applied = -1;
    while (!disposed && applied !== revision) {
      const current = revision;
      const settings = await options.load();
      if (disposed) return;
      if (current !== revision) continue;
      await options.apply(settings);
      applied = current;
    }
  }

  return {
    request(): Promise<void> {
      if (disposed) return Promise.resolve();
      revision++;
      if (!running) {
        running = drain().finally(() => { running = null; });
      }
      return running;
    },
    dispose() { disposed = true; },
  };
}
