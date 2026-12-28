// Run node assets/render-steam.mjs to update the 3x alpha mask. Time is an angle
// so the last frame flows into the first without a dissolve or a duplicate.
import { execFileSync } from 'node:child_process'

const scale = 3
const width = 24 * scale, height = 16 * scale
const rate = 20, frames = 8 * rate
const { sin, cos, exp, PI } = Math

function fade(t) {
  t = Math.min(1, Math.max(0, t))
  return t*t*(3 - 2*t)
}

// Follow a rising sheet of vapour back through a pair of travelling eddies.
// The airflow is still at the coffee and picks up as the vapour rises.
function density(x, y, t, depth) {
  const drift = fade(y / 9)
  const rise = t - y * 0.094
  x -= drift * (1.85*sin(2*rise) + 0.89*sin(3*rise + depth + y*0.22))
  for (const side of [-1, 1]) {
    const turn = 3*t + side*2 + depth
    const cx = side*3 + 2.3*cos(2*t + side*3 + depth)
    const cy = ((turn / (2*PI) % 1 + 1) % 1) * 30 - 7
    const dx = x - cx, dy = y - cy
    const a = side * 2.55 * drift * exp(-(dx*dx + dy*dy) / 8.8)
    x = cx + dx*cos(a) - dy*sin(a)
    y = cy + dx*sin(a) + dy*cos(a)
  }

  let mist = 0
  for (const i of [-1, 0, 1]) {
    const phase = t - y * (0.068 + i*0.009)
    const p = 4*phase + i*4.3 + depth
    const bend = 1.03*sin(p + 0.085*y) + 0.56*cos(7*phase + i + depth)
    const d = x - i*(5.1 - 0.085*y) - depth - bend - 0.33*sin(12*phase + x) + 0.12*sin(x + y - 17*t)
    const r = 0.48 + 0.027*y + 0.16*sin(p + i)
    const strand = exp(-d*d/(r*r))
    const haze = exp(-d*d/(6*r*r))
    mist += (0.63 + 0.325*cos(p + 3*i) + 0.16*sin(9*phase)) * (strand + 0.38*haze)
  }
  return mist
}

function opacity(x, y, t) {
  const edge = fade(y / 4) * fade((16 - y) / 8) * fade((12 - Math.abs(x)) / 4)
  const mist = density(x, y, t, 0) + 0.34*density(x, y, t, 1.45)
  return edge * (1 - exp(-mist * 0.71))
}

const pixels = Buffer.alloc(frames * width * height * 2, 255)
let byte = 1
for (let f = 0; f < frames; f++) {
  for (let row = 0; row < height; row++) {
    for (let col = 0; col < width; col++) {
      const x = (col + 0.5) / scale - 12
      const y = 16 - (row + 0.5) / scale
      pixels[byte] = Math.round(255 * opacity(x, y, 2*PI*f/frames))
      byte += 2
    }
  }
}

execFileSync('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'rawvideo', '-pixel_format', 'ya8',
  '-video_size', width+'x'+height, '-framerate', String(rate), '-i', 'pipe:0',
  '-plays', '0', '-pred', 'mixed', '-f', 'apng', 'steam.png'], { input: pixels, cwd: import.meta.dirname })
