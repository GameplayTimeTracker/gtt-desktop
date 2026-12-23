import vue from '@vitejs/plugin-vue'
import svgLoader from 'vite-svg-loader'
import { defineConfig } from 'vitest/config'
import { noRawHtml } from './build/no-raw-html.ts'

export default defineConfig({
  // As in the apps: raw HTML is rejected at compile time (ADR 0011), and icons load with `?component`.
  plugins: [vue({ template: { compilerOptions: { nodeTransforms: [noRawHtml] } } }), svgLoader()],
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
  },
})
