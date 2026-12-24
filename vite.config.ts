import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// The UI is only ever loaded inside the Tauri window; there is no backend HTTP server to proxy to.
export default defineConfig({
  root: 'web',
  plugins: [react()],
  clearScreen: false,
  build: { outDir: '../dist', emptyOutDir: true, target: 'es2022' },
  server: { port: 5317, strictPort: true, host: '127.0.0.1' },
});
