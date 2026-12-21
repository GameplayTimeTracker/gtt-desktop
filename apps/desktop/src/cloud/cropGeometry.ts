// The geometry of the crop square of the profile picture (ADR 0087, ADR 0090 § Pictures). It is the same as in the web
// UI. The square lives in the pixels of the preview that the core sends (a PNG of at most 1024 pixels on the longer
// side); `toImageSquare` turns it into the pixels of the image itself, which is what `pictures_upload` takes. The core
// clamps the square again, so this code only keeps the frame inside the picture that the user sees.

export interface Square {
  x: number
  y: number
  size: number
}

/** The smallest square: 32 pixels, or the whole short side of a smaller image. */
export const minSize = (width: number, height: number): number =>
  Math.min(32, Math.min(width, height))

/** The largest square in the middle of the image. */
export function initialSquare(width: number, height: number): Square {
  const size = Math.min(width, height)
  return { x: Math.round((width - size) / 2), y: Math.round((height - size) / 2), size }
}

/** The square, moved and resized the least that is needed to lie inside the image. Whole pixels. */
export function clampSquare(square: Square, width: number, height: number): Square {
  const size = Math.round(
    Math.min(Math.max(square.size, minSize(width, height)), Math.min(width, height)),
  )
  const x = Math.round(Math.min(Math.max(square.x, 0), width - size))
  const y = Math.round(Math.min(Math.max(square.y, 0), height - size))
  return { x, y, size }
}

export const moveSquare = (
  square: Square,
  dx: number,
  dy: number,
  width: number,
  height: number,
): Square => clampSquare({ ...square, x: square.x + dx, y: square.y + dy }, width, height)

/** Grows (or, when `delta` is negative, shrinks) the square around its centre, as far as the image allows. */
export function resizeSquare(square: Square, delta: number, width: number, height: number): Square {
  const centreX = square.x + square.size / 2
  const centreY = square.y + square.size / 2
  const size = Math.round(
    Math.min(Math.max(square.size + delta, minSize(width, height)), Math.min(width, height)),
  )
  return clampSquare({ x: centreX - size / 2, y: centreY - size / 2, size }, width, height)
}

/** Resizes by the bottom-right corner: the top-left corner stays, as far as the image allows. */
export function dragCorner(square: Square, delta: number, width: number, height: number): Square {
  const size = Math.round(
    Math.min(
      Math.max(square.size + delta, minSize(width, height)),
      width - square.x,
      height - square.y,
    ),
  )
  return clampSquare({ ...square, size }, width, height)
}

/**
 * A square of the preview as a square of the image. `preview` and `image` are the sizes of the two. The result is in
 * whole pixels and lies inside the image.
 */
export function toImageSquare(
  square: Square,
  preview: { width: number; height: number },
  image: { width: number; height: number },
): Square {
  const factor = image.width / preview.width
  return clampSquare(
    {
      x: Math.round(square.x * factor),
      y: Math.round(square.y * factor),
      size: Math.max(1, Math.round(square.size * factor)),
    },
    image.width,
    image.height,
  )
}
