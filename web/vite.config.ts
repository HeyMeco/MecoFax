import { defineConfig, type PluginOption } from 'vite';
import { svelte } from '@sveltejs/vite-plugin-svelte';

export default defineConfig(async ({ mode, command }) => {
  const plugins: PluginOption[] = [svelte()];
  const useMock = command === 'serve' && mode === 'mock';
  if (useMock) {
    // Imported lazily so the mock never ends up in the production bundle.
    const { mockApi } = await import('./mock/plugin.ts');
    plugins.push(mockApi());
  }
  return {
    plugins,
    server: {
      port: 5173,
      proxy: useMock
        ? undefined
        : {
            '/api': { target: 'http://localhost:8080', changeOrigin: false, ws: false },
            '/health': { target: 'http://localhost:8080' },
          },
    },
    build: {
      outDir: 'dist',
      emptyOutDir: true,
      target: 'es2022',
      chunkSizeWarningLimit: 800,
    },
    test: {
      include: ['src/**/*.test.ts'],
      environment: 'node',
    },
  };
});
