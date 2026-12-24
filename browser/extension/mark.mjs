// The living brackets of the series, the same geometry as `src/ui/mark.rs` in the application.
const SPIKES = [[12, 4.4, 6.2], [22, 5.4, 11.5], [37.5, 5.2, 11], [66.5, 5.2, 11], [82, 5.4, 11.5], [92, 4.4, 6.2]]
const at = s => s <= 22 ? [39 - s, 20] : s <= 82 ? [17, s - 2] : [s - 65, 80]
const normal = s => s === 22 ? -135 : s === 82 ? 135 : s < 22 ? -90 : s < 82 ? 180 : 90

function spike(a, c, b, degrees, length) {
  const t = degrees * Math.PI / 180, dx = Math.cos(t), dy = Math.sin(t)
  let px = -dy, py = dx
  if ((a[0] - b[0]) * px + (a[1] - b[1]) * py < 0) { px = -px; py = -py }
  const knee = p => [p[0] * .42 + c[0] * .58 + dx * length * .3, p[1] * .42 + c[1] * .58 + dy * length * .3]
  const x = c[0] + dx * length, y = c[1] + dy * length, r = Math.min(.55, length * .18)
  const put = list => list.map(n => n.toFixed(2)).join(' ')
  return `M${put(a)}Q${put([...knee(a), x + px * r - dx * r, y + py * r - dy * r])}` +
    `Q${put([x, y, x - px * r - dx * r, y - py * r - dy * r])}Q${put([...knee(b), ...b])}L${put(c)}Z`
}

export function brackets({ time = 0, pointer = null, near = 0, burst = 0 } = {}) {
  let d = ''
  for (const right of [false, true]) {
    const flip = p => right ? [100 - p[0], p[1]] : p
    d += right ? 'M61 20H83V80H61V71.5H75V28.5H61Z' : 'M39 20H17V80H39V71.5H25V28.5H39Z'
    SPIKES.forEach(([s, w, length], i) => {
      const c = flip(at(s)), seed = i + (right ? 7.3 : 0)
      let k = time ? 1 + .085 * Math.sin(time * 1.7 + seed * 1.9) + .045 * Math.sin(time * 2.9 + seed * 4.1) : 1
      if (pointer) k += near * .62 * Math.exp(-((c[0] - pointer[0]) ** 2 + (c[1] - pointer[1]) ** 2) / 620)
      k += burst * (.55 + .3 * Math.sin(seed * 2.3 + time * 24))
      d += spike(flip(at(s - w)), c, flip(at(s + w)), right ? 180 - normal(s) : normal(s), length * k)
    })
  }
  return d
}

const mark = globalThis.document?.getElementById('mark')
if (mark) {
  const path = mark.firstElementChild
  const state = { time: 0, pointer: null, near: 0, burst: 0 }
  let last = 0, inside = false
  path.setAttribute('d', brackets())
  const frame = now => {
    const dt = Math.min((now - last) / 1000, .05)
    last = now
    state.time += dt
    state.burst *= Math.exp(-dt * 5.2)
    state.near += ((inside ? 1 : 0) - state.near) * (1 - Math.exp(-dt * 9))
    path.setAttribute('d', brackets(state))
    requestAnimationFrame(frame)
  }
  if (!matchMedia('(prefers-reduced-motion:reduce)').matches) {
    addEventListener('pointermove', e => {
      const box = mark.getBoundingClientRect(), unit = 100 / box.width
      state.pointer = [(e.clientX - box.x) * unit, (e.clientY - box.y) * unit]
      inside = true
    })
    document.documentElement.addEventListener('pointerleave', () => { inside = false })
    addEventListener('click', () => { state.burst = 1 })
    requestAnimationFrame(now => { last = now; frame(now) })
  }
}
