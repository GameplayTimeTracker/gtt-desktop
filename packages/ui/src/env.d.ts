// For the package's own type check and tests. An app that uses the package has vite-svg-loader's types instead.
declare module '*.svg?component' {
  import type { Component } from 'vue'
  const component: Component
  export default component
}
