// @vitest-environment node
import { describe, expect, it } from 'vitest'
import {
  clampSquare,
  dragCorner,
  initialSquare,
  minSize,
  moveSquare,
  resizeSquare,
  toImageSquare,
} from './cropGeometry'

describe('initialSquare', () => {
  it('is the largest centred square', () => {
    expect(initialSquare(400, 200)).toEqual({ x: 100, y: 0, size: 200 })
    expect(initialSquare(200, 401)).toEqual({ x: 0, y: 101, size: 200 })
    expect(initialSquare(100, 100)).toEqual({ x: 0, y: 0, size: 100 })
  })
})

describe('clampSquare', () => {
  it('moves a square back inside the image', () => {
    expect(clampSquare({ x: -5, y: 190, size: 50 }, 400, 200)).toEqual({ x: 0, y: 150, size: 50 })
    expect(clampSquare({ x: 390, y: 0, size: 50 }, 400, 200)).toEqual({ x: 350, y: 0, size: 50 })
  })
  it('shrinks a square that is too big and grows one that is too small', () => {
    expect(clampSquare({ x: 0, y: 0, size: 999 }, 400, 200).size).toBe(200)
    expect(clampSquare({ x: 0, y: 0, size: 3 }, 400, 200).size).toBe(32)
  })
})

describe('minSize', () => {
  it('is 32 pixels, or the short side of a tiny image', () => {
    expect(minSize(400, 200)).toBe(32)
    expect(minSize(20, 400)).toBe(20)
  })
})

describe('moveSquare', () => {
  it('moves and stops at the edges', () => {
    const square = { x: 100, y: 0, size: 200 }
    expect(moveSquare(square, 10, 5, 400, 200)).toEqual({ x: 110, y: 0, size: 200 })
    expect(moveSquare(square, 500, 0, 400, 200).x).toBe(200)
    expect(moveSquare(square, -500, 0, 400, 200).x).toBe(0)
  })
})

describe('resizeSquare', () => {
  it('grows around the centre', () => {
    expect(resizeSquare({ x: 100, y: 50, size: 100 }, 20, 400, 200)).toEqual({
      x: 90,
      y: 40,
      size: 120,
    })
  })
  it('stops at the image and at the minimum', () => {
    expect(resizeSquare({ x: 100, y: 50, size: 100 }, 500, 400, 200)).toEqual({
      x: 50,
      y: 0,
      size: 200,
    })
    expect(resizeSquare({ x: 100, y: 50, size: 40 }, -500, 400, 200).size).toBe(32)
  })
  it('keeps the square inside when it grows at an edge', () => {
    expect(resizeSquare({ x: 0, y: 0, size: 100 }, 40, 400, 200)).toEqual({ x: 0, y: 0, size: 140 })
  })
})

describe('dragCorner', () => {
  it('keeps the top-left corner and stops at the edge', () => {
    expect(dragCorner({ x: 300, y: 0, size: 50 }, 500, 400, 200)).toEqual({
      x: 300,
      y: 0,
      size: 100,
    })
  })
})

describe('toImageSquare', () => {
  it('scales a square of a half-size preview to image pixels', () => {
    expect(
      toImageSquare(
        { x: 10, y: 20, size: 100 },
        { width: 500, height: 250 },
        { width: 1000, height: 500 },
      ),
    ).toEqual({ x: 20, y: 40, size: 200 })
  })
  it('keeps the result inside the image after rounding', () => {
    const square = toImageSquare(
      { x: 250, y: 0, size: 250 },
      { width: 499, height: 250 },
      { width: 1000, height: 500 },
    )
    expect(square.x + square.size).toBeLessThanOrEqual(1000)
    expect(square.y + square.size).toBeLessThanOrEqual(500)
  })
  it('is the identity when the preview is the image', () => {
    const size = { width: 300, height: 200 }
    expect(toImageSquare({ x: 5, y: 6, size: 100 }, size, size)).toEqual({ x: 5, y: 6, size: 100 })
  })
})
