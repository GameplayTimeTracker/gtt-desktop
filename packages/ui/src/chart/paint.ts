// Draws a scene on a canvas, with the same steps, sizes and order as the SVG of PlaytimeChart.vue (ADR 0099 § 5). It
// needs only the part of the 2D context that it names, so a test can record what it paints.
import { LABEL_SIZE, type SceneMark } from './scene.ts'
import type { SeriesName } from './palettes.ts'
import type { Step } from './shapes.ts'

export type PaintContext = Pick<
  CanvasRenderingContext2D,
  | 'beginPath'
  | 'moveTo'
  | 'lineTo'
  | 'bezierCurveTo'
  | 'closePath'
  | 'fill'
  | 'stroke'
  | 'fillRect'
  | 'fillText'
  | 'measureText'
  | 'save'
  | 'restore'
  | 'translate'
  | 'fillStyle'
  | 'strokeStyle'
  | 'lineWidth'
  | 'lineJoin'
  | 'lineCap'
  | 'font'
  | 'textAlign'
  | 'textBaseline'
>

/** The colors of the picture, by role. */
export interface ChartColors {
  /** The panel behind the chart, opaque. */
  panel: string
  /** The title, today's label, the names of the legend. */
  text: string
  /** The axis, its labels, the times of the legend. */
  muted: string
  grid: string
  fill: Record<SeriesName, string>
  edge: Record<SeriesName, string>
}

/** The widths of the strokes. The style block of the component has the same numbers. */
export const EDGE_WIDTH = 1
export const MARKER_EDGE_WIDTH = 1.25
/** The ring in the panel's color around a marker: it keeps the marker apart from the lines that cross it. */
export const MARKER_HALO_WIDTH = 4.5

export const fontOf = (size: number, weight: 400 | 600, family: string): string =>
  `${weight} ${size}px ${family}`

function trace(ctx: PaintContext, steps: readonly Step[]): void {
  ctx.beginPath()
  for (const step of steps) {
    if (step[0] === 'M') ctx.moveTo(step[1], step[2])
    else if (step[0] === 'L') ctx.lineTo(step[1], step[2])
    else if (step[0] === 'C') {
      ctx.bezierCurveTo(step[1], step[2], step[3], step[4], step[5], step[6])
    } else ctx.closePath()
  }
}

/** Paints marks in their order. */
export function paintMarks(
  ctx: PaintContext,
  marks: readonly SceneMark[],
  colors: ChartColors,
  family: string,
): void {
  ctx.lineJoin = 'round'
  for (const mark of marks) {
    switch (mark.kind) {
      case 'rule':
        ctx.lineCap = 'butt'
        ctx.lineWidth = 1
        ctx.strokeStyle = mark.role === 'grid' ? colors.grid : colors.muted
        ctx.beginPath()
        ctx.moveTo(mark.x1, mark.y1)
        ctx.lineTo(mark.x2, mark.y2)
        ctx.stroke()
        break
      case 'text':
        ctx.font = fontOf(LABEL_SIZE, mark.role === 'today' ? 600 : 400, family)
        ctx.fillStyle = mark.role === 'today' ? colors.text : colors.muted
        ctx.textAlign = mark.anchor === 'end' ? 'right' : 'center'
        ctx.textBaseline = 'alphabetic'
        ctx.fillText(mark.text, mark.x, mark.y)
        break
      case 'bar':
        trace(ctx, mark.outline)
        ctx.fillStyle = mark.solid ? colors.edge[mark.series] : colors.fill[mark.series]
        ctx.fill()
        if (!mark.solid) {
          ctx.lineWidth = EDGE_WIDTH
          ctx.strokeStyle = colors.edge[mark.series]
          ctx.stroke()
        }
        break
      case 'line':
        ctx.lineCap = 'round'
        ctx.lineWidth = mark.width
        ctx.strokeStyle = colors.edge[mark.series]
        trace(ctx, mark.outline)
        ctx.stroke()
        break
      case 'marker':
        trace(ctx, mark.outline)
        ctx.lineWidth = MARKER_HALO_WIDTH
        ctx.strokeStyle = colors.panel
        ctx.stroke()
        // The hole of the ring stays open, on the panel's color.
        ctx.fillStyle = colors.panel
        ctx.fill()
        ctx.fillStyle = colors.fill[mark.series]
        ctx.fill('evenodd')
        ctx.lineWidth = MARKER_EDGE_WIDTH
        ctx.strokeStyle = colors.edge[mark.series]
        ctx.stroke()
        break
    }
  }
}
