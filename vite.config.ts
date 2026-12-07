import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { defineConfig, type HttpProxy } from 'vite';
import react from '@vitejs/plugin-react';

function readLocalHttpToken(): string | null {
  const envTok = process.env.BACKTEXT_HTTP_TOKEN?.trim();
  if (envTok) return envTok;
  try {
    const tokenPath = path.join(os.homedir(), '.backtext-data', 'http.token');
    const diskTok = fs.readFileSync(tokenPath, 'utf8').trim();
    return diskTok || null;
  } catch {
    return null;
  }
}

function attachLocalAuthProxy(proxy: HttpProxy.Server): void {
  proxy.on('proxyReq', (proxyReq) => {
    const token = readLocalHttpToken();
    if (token && !proxyReq.getHeader('authorization')) {
      proxyReq.setHeader('Authorization', `Bearer ${token}`);
    }
  });
}

export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    host: '127.0.0.1',
    port: 5173,
    strictPort: true,
    watch: {
      ignored: ['**/target/**', '**/src-tauri/**', '**/crates/**', '**/macos-sensor/**'],
    },
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:39421',
        changeOrigin: true,
        configure: attachLocalAuthProxy,
      },
      '/mcp': {
        target: 'http://127.0.0.1:39421',
        changeOrigin: true,
        configure: attachLocalAuthProxy,
      },
    },
  },
  test: {
    environment: 'jsdom',
  },
});
