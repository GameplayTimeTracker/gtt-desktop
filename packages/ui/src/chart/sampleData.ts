// The fixed data of the palette editor's preview: a week with ten games and others, so every color of a palette shows.
// The game numbers are the color numbers. Game 1 is the most played, as in a real chart.
import type { ChartData } from './data.ts'
import { addDays } from './dates.ts'
import { PALETTE_SIZE } from './palettes.ts'

const HOUR = 3_600_000
/** How much of each game the days have, in turn, so that the lines cross. */
const SHAPE = [1, 0.6, 0.9, 0.4, 0.75, 0.5, 0.85]

export const PALETTE_SAMPLE: ChartData = {
  unit: 'day',
  today: null,
  games: Array.from({ length: PALETTE_SIZE }, (_, i) => ({ id: `${i}`, name: `Game ${i + 1}` })),
  otherGames: 3,
  buckets: SHAPE.map((_, day) => {
    const date = addDays('2026-01-05', day)
    return {
      from: date,
      to: date,
      values: Array.from(
        { length: PALETTE_SIZE },
        (_unused, game) =>
          (HOUR * (PALETTE_SIZE - game * 0.6) * SHAPE[(day + game * 3) % SHAPE.length]!) / 5,
      ),
      other: HOUR * 0.5,
    }
  }),
}
