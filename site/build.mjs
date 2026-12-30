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

const locales = { en: 'en_US', fr: 'fr_FR', es: 'es_ES' }
const app = (lang, t) => ({
  '@context': 'https://schema.org',
  '@type': 'SoftwareApplication',
  name: 'Secousse',
  description: t.description,
  applicationCategory: 'MultimediaApplication',
  operatingSystem: 'macOS, Windows, Linux, Android',
  url: `${site}/${lang}/`,
  image: `${site}/social-${lang}.jpg`,
  downloadUrl: latest,
  inLanguage: lang,
  offers: { '@type': 'Offer', price: 0, priceCurrency: 'EUR' },
})

const page = (lang, t) => `<!doctype html>
<html lang="${lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${t.title}</title>
<meta name="description" content="${t.description}">
<meta name="google-site-verification" content="D2R9AggHCjMXaW2XBVx2GEMsRD5VPM1Ekpq-2vDl714">
<link rel="canonical" href="${site}/${lang}/">
${languages.map((l) => `<link rel="alternate" hreflang="${l}" href="${site}/${l}/">`).join('\n')}
<link rel="alternate" hreflang="x-default" href="${site}/">
<meta property="og:type" content="website">
<meta property="og:site_name" content="Secousse">
<meta property="og:locale" content="${locales[lang]}">
${languages.filter((l) => l !== lang).map((l) => `<meta property="og:locale:alternate" content="${locales[l]}">`).join('\n')}
<meta property="og:title" content="${t.title}">
<meta property="og:description" content="${t.description}">
<meta property="og:image" content="${site}/social-${lang}.jpg">
<meta property="og:image:width" content="2560">
<meta property="og:image:height" content="1280">
<meta property="og:image:alt" content="${t.windowAlt}">
<meta property="og:url" content="${site}/${lang}/">
<meta name="twitter:card" content="summary_large_image">
<meta name="theme-color" content="#24306f">
<link rel="icon" type="image/png" href="/icon.png">
<link rel="apple-touch-icon" href="/touch-icon.png">
<script type="application/ld+json">${JSON.stringify(app(lang, t))}</script>
<link rel="preload" href="/anybody.woff2" as="font" type="font/woff2" crossorigin>
<link rel="preload" href="/hanken.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/style.css">
<script src="/system.js"></script>
<script src="/plausible.js" defer></script>
<script async src="https://plausible.noewen.com/js/pa-_3bxJYu3LzOKht2qpvRSL.js"></script>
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
    <div class="wrap">${trace}</div>
  </div>
  <div class="intro wrap">
    <p class="lead">${t.lead}</p>
    <div class="get">
      <div class="for for-any"><a class="button" href="${latest}">${t.download}</a><p>${t.any}</p></div>
${Object.entries(systems).map(([id, name]) => `      <div class="for for-${id}"><a class="button" data-file="${id}" href="${latest}">${icon(id)}${t.downloadFor} ${name}</a><p>${t.notes[id]} <a href="#install">${t.others}</a></p></div>`).join('\n')}
    </div>
  </div>
  <div class="stage wrap">
    <img class="window" src="/window-${lang}.webp" srcset="/window-${lang}-small.webp 1260w, /window-${lang}.webp 2520w" sizes="${sizes}" width="2520" height="1149" alt="${t.windowAlt}">
    <img class="phone" src="/phone-lives-${lang}.webp" width="810" height="1800" alt="${t.livesAlt}">
  </div>
</header>

<main>
  <section class="wrap grid">
    <h2>${t.grid[0]}</h2>
    <p>${t.grid[1]}</p>
    <img class="window" src="/grid-${lang}.webp" srcset="/grid-${lang}-small.webp 1260w, /grid-${lang}.webp 2520w" sizes="${sizes}" width="2520" height="1205" loading="lazy" alt="${t.gridAlt}">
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
      <img class="phone" src="/phone-chat-${lang}.webp" width="810" height="1800" loading="lazy" alt="${t.chatAlt}">
    </div>
  </section>

  <section class="wrap install" id="install">
    <h2>${t.install}</h2>
    <div class="systems">
      <article id="mac"><h3>${icon('mac')}macOS</h3><p>${t.mac[0]}</p><p>${t.mac[1]}</p><pre><code>/usr/bin/xattr -dr com.apple.quarantine /Applications/Secousse.app</code></pre><a data-file="mac" href="${latest}">${t.downloadFor} macOS</a></article>
      <article id="windows"><h3>${icon('windows')}Windows</h3><p>${t.windows[0]}</p><p>${t.windows[1]}</p><a data-file="windows" href="${latest}">${t.downloadFor} Windows</a></article>
      <article id="android"><h3>${icon('android')}Android</h3><p>${t.droid[0]}</p><p>${t.droid[1]}</p><a data-file="android" href="${latest}">${t.downloadFor} Android</a></article>
      <article id="linux"><h3>${icon('linux')}Linux</h3><p>${t.linux[0]}</p><p>${t.linux[1]}</p><pre><code>sudo apt install ./secousse_*.deb</code></pre><a data-file="linux" href="${latest}">${t.downloadFor} Linux</a></article>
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

const alternates = [...languages.map((l) => [l, `${site}/${l}/`]), ['x-default', `${site}/`]]
  .map(([l, url]) => `    <xhtml:link rel="alternate" hreflang="${l}" href="${url}"/>`).join('\n')
writeFileSync(here('public/sitemap.xml'), `<?xml version="1.0" encoding="UTF-8"?>
<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">
${languages.map((l) => `  <url>\n    <loc>${site}/${l}/</loc>\n${alternates}\n  </url>`).join('\n')}
</urlset>
`)
writeFileSync(here('public/robots.txt'), `User-agent: *\nAllow: /\n\nSitemap: ${site}/sitemap.xml\n`)
