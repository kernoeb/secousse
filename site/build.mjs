// Writes public/<language>/index.html for each language of texts.mjs.
import { mkdirSync, readFileSync, writeFileSync } from 'node:fs'
import { texts } from './texts.mjs'

const here = (file) => new URL(file, import.meta.url)
const site = 'https://secousse.pages.dev'
const repo = 'https://github.com/kernoeb/secousse'
const latest = `${repo}/releases/latest`
const systems = { mac: 'macOS', windows: 'Windows', android: 'Android', linux: 'Linux' }
const trace = readFileSync(here('trace.svg'), 'utf8').trim()
// Material Design Icons (Apache 2.0), each moved so that it looks centred.
const boxes = { mac: '0 .8 24 24', windows: '-.5 .5 24 24', android: '0 1.2 24 24', linux: '0 0 24 24' }
const icon = (id) => `<svg class="icon" viewBox="${boxes[id]}" aria-hidden="true"><path d="${readFileSync(here(`icons/${id}.svg`), 'utf8').match(/ d="([^"]+)"/)[1]}"/></svg>`
const word = [...'Secousse'].map((c, i) => `<span style="--i:${i}">${c}</span>`).join('')
const sizes = '(max-width: 1200px) 92vw, 1120px'
const languages = Object.keys(texts)

const page = (lang, t) => `<!doctype html>
<html lang="${lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${t.title}</title>
<meta name="description" content="${t.description}">
<link rel="canonical" href="${site}/${lang}/">
${languages.map((l) => `<link rel="alternate" hreflang="${l}" href="${site}/${l}/">`).join('\n')}
<link rel="alternate" hreflang="x-default" href="${site}/">
<meta property="og:title" content="Secousse">
<meta property="og:description" content="${t.description}">
<meta property="og:image" content="${site}/social-preview.jpg">
<meta property="og:url" content="${site}/">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#24306f">
<link rel="icon" href="/icon.png">
<link rel="preload" href="/anybody.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="/hanken.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/style.css">
<script src="/system.js"></script>
<script src="/download.js" defer></script>
<script src="/title.js" defer></script>
</head>
<body>
<header class="hero">
  <div class="top wrap">
    <img src="/icon.png" width="56" height="56" alt="">
    <a href="${repo}">${t.source}</a>
  </div>
  <div class="title">
    <h1 class="wrap" aria-label="Secousse"><span aria-hidden="true">${word}</span></h1>
    ${trace}
  </div>
  <div class="intro wrap">
    <p class="lead">${t.lead}</p>
    <div class="get">
      <div class="for for-any"><a class="button" href="${latest}">${t.download}</a><p>${t.any}</p></div>
${Object.entries(systems).map(([id, name]) => `      <div class="for for-${id}"><a class="button" data-file="${id}" href="${latest}">${icon(id)}${t.downloadFor} ${name}</a><p>${t.notes[id]} <a href="#install">${t.others}</a></p></div>`).join('\n')}
    </div>
  </div>
  <div class="stage wrap">
    <img class="window" src="/window.webp" srcset="/window-small.webp 1260w, /window.webp 2520w" sizes="${sizes}" width="2520" height="1147" alt="${t.windowAlt}">
    <img class="phone" src="/phone-lives.webp" width="810" height="1800" alt="${t.livesAlt}">
  </div>
</header>

<main>
  <section class="wrap grid">
    <h2>${t.grid[0]}</h2>
    <p>${t.grid[1]}</p>
    <img class="window" src="/grid.webp" srcset="/grid-small.webp 1260w, /grid.webp 2520w" sizes="${sizes}" width="2520" height="1204" loading="lazy" alt="${t.gridAlt}">
  </section>

  <section class="wrap facts">
${t.facts.map(([title, text]) => `    <div><h3>${title}</h3><p>${text}</p></div>`).join('\n')}
  </section>

  <section class="android">
    <div class="wrap">
      <div>
        <h2>${t.android[0]}</h2>
        <p>${t.android[1]}</p>
      </div>
      <img class="phone" src="/phone-chat.webp" width="810" height="1800" loading="lazy" alt="${t.chatAlt}">
    </div>
  </section>

  <section class="wrap install" id="install">
    <h2>${t.install}</h2>
    <div class="systems">
      <article id="mac"><h3>${icon('mac')}macOS</h3><p>${t.mac[0]}</p><p>${t.mac[1]}</p><pre><code>/usr/bin/xattr -dr com.apple.quarantine /Applications/Secousse.app</code></pre><a data-file="mac" href="${latest}">${t.downloadFor} macOS</a></article>
      <article id="windows"><h3>${icon('windows')}Windows</h3><p>${t.windows[0]}</p><p>${t.windows[1]}</p><a data-file="windows" href="${latest}">${t.downloadFor} Windows</a></article>
      <article id="android"><h3>${icon('android')}Android</h3><p>${t.droid[0]}</p><p>${t.droid[1]}</p><a data-file="android" href="${latest}">${t.downloadFor} Android</a></article>
      <article id="linux"><h3>${icon('linux')}Linux</h3><p>${t.linux[0]}</p><p>${t.linux[1]} <code>sudo apt install ./&lt;${t.linux[2]}&gt;.deb</code></p><a data-file="linux" href="${latest}">${t.downloadFor} Linux</a></article>
    </div>
    <p class="older">${t.older[0]}<a href="${repo}/releases/tag/v0.4.5">${t.older[1]}</a>${t.older[2]}</p>
  </section>
</main>

<footer class="wrap">
  <p>${t.legal}</p>
  <p><a href="${repo}">GitHub</a> <a href="${repo}/releases">${t.versions}</a> <a href="${repo}/issues">${t.report}</a></p>
  <nav aria-label="${t.language}">${languages.map((l) => (l === lang ? `<span aria-current="page">${t.name}</span>` : `<a href="/${l}/" lang="${l}" hreflang="${l}">${texts[l].name}</a>`)).join(' ')}</nav>
</footer>
</body>
</html>
`

for (const lang of languages) {
  mkdirSync(here(`public/${lang}/`), { recursive: true })
  writeFileSync(here(`public/${lang}/index.html`), page(lang, texts[lang]))
}
