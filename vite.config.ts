import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

const host = process.env.TAURI_DEV_HOST;

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host
      ? {
          protocol: 'ws',
          host,
          port: 1421,
        }
      : undefined,
    watch: {
      // pastas de plugin são lidas pelo Rust e não passam pelo bundler; deixar
      // o watcher fora delas evita travar o rename da instalação no Windows
      ignored: ['**/src-tauri/**', '**/plugins/**'],
    },
  },
});
