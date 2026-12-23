import { noRawHtml } from '@gtt/ui/build/no-raw-html'
import vue from '@vitejs/plugin-vue'
import svgLoader from 'vite-svg-loader'
import { configDefaults, defineConfig } from 'vitest/config'

const DEV_CSP = [
  "default-src 'self'",
  "script-src 'self'",
  "style-src 'self' 'unsafe-inline'",
  "img-src 'self' asset: http://asset.localhost data:",
  "connect-src 'self' ws://localhost:1420 ipc: http://ipc.localhost",
  "object-src 'none'",
  "base-uri 'none'",
  "frame-src 'none'",
  "form-action 'none'",
].join('; ')

const isDebug = Boolean(process.env.TAURI_ENV_DEBUG)

export default defineConfig({
  plugins: [
    // Rejects raw-HTML template constructs at compile time (ADR 0011).
    vue({ template: { compilerOptions: { nodeTransforms: [noRawHtml] } } }),
    svgLoader({
      // A plain `import x from 'a.svg'` yields a URL; icons opt in with `?component`.
      defaultImport: 'url',
      svgo: true,
      svgoConfig: {
        plugins: [
          {
            name: 'preset-default',
            params: { overrides: { removeViewBox: false } },
          },
        ],
      },
    }),
  ],

  // Tauri settings, see https://v2.tauri.app/start/frontend/vite/
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    // Tauri applies its CSP only to pages it serves itself, so under `tauri dev` the dev server must send one.
    // Same policy as tauri.conf.json, relaxed only for Vite: it injects styles from JS and uses a websocket for HMR.
    headers: { 'Content-Security-Policy': DEV_CSP },
    watch: {
      // Rust rebuilds must not trigger a frontend reload.
      ignored: ['**/src-tauri/**'],
    },
  },
  envPrefix: ['VITE_', 'TAURI_ENV_*'],
  build: {
    // Tauri uses WebView2 (Chromium) on Windows and WebKit on macOS and Linux.
    target: process.env.TAURI_ENV_PLATFORM === 'windows' ? 'chrome105' : 'safari13',
    minify: !isDebug,
    sourcemap: isDebug,
  },

  test: {
    // A test file that needs no page says `@vitest-environment node` in its first line: jsdom takes long to start.
    environment: 'jsdom',
    // Loads jsdom once per worker, not once per file. Each file still has its own context.
    pool: 'vmForks',
    // A worker above this starts again: contexts that are done can keep memory.
    vmMemoryLimit: '512MB',
    // Only a guard against a test that hangs. The default of 5 s also stops good tests on a busy machine.
    testTimeout: 20_000,
    hookTimeout: 20_000,
    setupFiles: ['src/test/intersection.ts', 'src/test/structuredClone.ts'],
    // The screenshot tests run in Playwright (playwright.config.ts), not here.
    exclude: [...configDefaults.exclude, 'e2e/**'],
  },
})
