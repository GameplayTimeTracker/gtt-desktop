import vue from '@vitejs/plugin-vue'
import svgLoader from 'vite-svg-loader'
import { defineConfig } from 'vitest/config'
import { noRawHtml } from './build/no-raw-html.ts'

export default defineConfig({
  // As in the apps: raw HTML is rejected at compile time (ADR 0011), and icons load with `?component`.
  plugins: [vue({ template: { compilerOptions: { nodeTransforms: [noRawHtml] } } }), svgLoader()],
  test: {
    environment: 'jsdom',
  },
})
