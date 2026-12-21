import { defineConfig } from '@playwright/test'

// The screenshot tests of the desktop's pages (ADR 0092, ADR 0094). They run against the Vite dev server with a fake
// core. In CI they check that every page opens without an error; locally, scripts/screenshots.sh also compares each
// page with the picture in the ignored folder e2e/__screenshots__. Both run in the Playwright container, whose
// version follows the @playwright/test version, so pictures do not change with the system's fonts.
export default defineConfig({
  testDir: 'e2e',
  snapshotPathTemplate: '{testDir}/__screenshots__/{arg}{ext}',
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  retries: 0,
  reporter: process.env.CI ? [['list'], ['html', { open: 'never' }]] : 'list',
  use: {
    baseURL: 'http://localhost:1420',
    viewport: { width: 1280, height: 800 },
    locale: 'en-GB',
    timezoneId: 'Europe/Budapest',
    reducedMotion: 'reduce',
    browserName: 'chromium',
  },
  expect: {
    toHaveScreenshot: { animations: 'disabled', caret: 'hide' },
  },
  webServer: {
    command: 'node_modules/.bin/vite --port 1420 --strictPort',
    url: 'http://localhost:1420',
    reuseExistingServer: !process.env.CI,
  },
})
