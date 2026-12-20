import { defineConfig } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';
import tailwindcss from '@tailwindcss/vite';

// Tauri webview entrypoint. Builds the Svelte + Tailwind UI into dist/.
const webTarget = process.env.AEROTAB_WEB_ORIGIN ?? 'http://127.0.0.1:7443';

export default defineConfig({
  clearScreen: false,
  server: {
    port: 5173,
    strictPort: true,
    proxy: {
      '/rpc': { target: webTarget, changeOrigin: false },
      '/api': { target: webTarget, changeOrigin: false },
      '/ws': { target: webTarget, ws: true, changeOrigin: false },
    },
  },
  build: {
    target: 'es2022',
    sourcemap: process.env.AEROTAB_SOURCEMAP === '1',
    outDir: 'dist',
    emptyOutDir: true,
  },
  plugins: [svelte(), tailwindcss()],
});
