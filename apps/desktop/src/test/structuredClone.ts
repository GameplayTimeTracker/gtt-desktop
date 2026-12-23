// Vitest's vmForks pool runs each test file in its own context, but `structuredClone` stays the one of Node and
// returns objects of the outer context. Their prototype is not the `Object.prototype` of the test, so the theme
// engine refuses them as not plain. In a browser there is one context. This rebuilds the clone in the context of the
// test; it is for plain data, which is all that the pages clone.
const outer = globalThis.structuredClone

function rebuild(value: unknown): unknown {
  if (Array.isArray(value)) return Array.from(value, rebuild)
  if (typeof value !== 'object' || value === null) return value
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, rebuild(item)]))
}

globalThis.structuredClone = <T>(value: T, options?: StructuredSerializeOptions): T =>
  rebuild(outer(value, options)) as T
