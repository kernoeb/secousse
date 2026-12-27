// After the opening, the title's letters widen near the mouse. The others
// narrow by as much, so the word keeps its width.
{
  const title = document.querySelector('.title h1')
  const letters = [...title.querySelectorAll('span span')]
  const widths = letters.map(() => 100)
  let targets = letters.map(() => 100)
  let centers = null
  let frame = 0

  const measure = () => {
    for (const letter of letters) letter.style.fontVariationSettings = ''
    centers = letters.map((letter) => {
      const box = letter.getBoundingClientRect()
      return box.left + box.width / 2
    })
  }

  const step = () => {
    let moving = false
    letters.forEach((letter, i) => {
      const left = targets[i] - widths[i]
      widths[i] += Math.abs(left) < 0.02 ? left : left * 0.14
      if (widths[i] !== targets[i]) moving = true
      letter.style.fontVariationSettings = `"wdth" ${widths[i].toFixed(3)}`
    })
    frame = moving ? requestAnimationFrame(step) : 0
  }
  const go = () => { frame ||= requestAnimationFrame(step) }

  const follow = (event) => {
    if (!centers) measure()
    const box = title.getBoundingClientRect()
    const reach = box.height * 0.9
    const near = Math.exp(-(((event.clientY - box.top - box.height / 2) / reach) ** 2))
    const pull = centers.map((x) => near * Math.exp(-(((event.clientX - x) / reach) ** 2)))
    const mean = pull.reduce((a, b) => a + b, 0) / pull.length
    targets = pull.map((p) => 100 + 26 * (p - mean))
    go()
  }

  const start = () => {
    const hero = document.querySelector('.hero')
    hero.addEventListener('pointermove', follow)
    hero.addEventListener('pointerleave', () => { targets = letters.map(() => 100); go() })
    addEventListener('resize', () => { centers = null })
  }

  if (matchMedia('(hover: hover) and (pointer: fine) and (prefers-reduced-motion: no-preference)').matches) {
    Promise.all([document.fonts.ready, ...title.getAnimations({ subtree: true }).map((a) => a.finished)]).then(start, () => {})
  }
}
