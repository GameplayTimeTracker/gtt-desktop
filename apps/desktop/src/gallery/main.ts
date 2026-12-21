// The component gallery: every shared component, class and icon of `@gtt/ui` on one page, in the theme that the
// `scheme` query names (`?scheme=light`, Dark otherwise). Only the dev server serves it (`/gallery.html`); the app's
// build leaves it out. The screenshot tests shoot it, so a change to a shared component shows in one place (ADR 0093).
// oxlint-disable-next-line import/no-unassigned-import -- global styles
import '@gtt/ui/theme/base.css'
import { applyTheme, BUILTIN_THEMES } from '@gtt/ui/theme'
import { createApp } from 'vue'
// oxlint-disable-next-line import/no-unassigned-import -- global styles
import '@gtt/ui/styles/components.css'
// oxlint-disable-next-line import/no-unassigned-import -- global styles
import '../styles/app.css'
import GalleryPage from './GalleryPage.vue'

const scheme =
  new URLSearchParams(window.location.search).get('scheme') === 'light' ? 'light' : 'dark'
applyTheme(BUILTIN_THEMES[scheme])
createApp(GalleryPage).mount('#app')
