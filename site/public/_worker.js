const languages = ['en', 'fr', 'es']

export function pick(header) {
  const wanted = (header ?? '').split(',').map((part) => {
    const [tag, ...options] = part.trim().toLowerCase().split(';')
    const q = options.map((o) => o.trim()).find((o) => o.startsWith('q='))
    return { language: tag.split('-')[0], q: q ? Number(q.slice(2)) || 0 : 1 }
  })
  wanted.sort((a, b) => b.q - a.q)
  return wanted.find((w) => w.q > 0 && languages.includes(w.language))?.language ?? 'en'
}

const plausible = 'https://plausible.noewen.com'

// Plausible through our own domain: ad blockers stop its usual address.
async function script() {
  const answer = await fetch(`${plausible}/js/pa-_3bxJYu3LzOKht2qpvRSL.js`)
  if (!answer.ok) return new Response(null, { status: 502 })
  return new Response(answer.body, {
    headers: {
      'Content-Type': 'application/javascript',
      'Cache-Control': 'public, max-age=14400',
      'X-Content-Type-Options': 'nosniff',
    },
  })
}

async function send(request) {
  const headers = new Headers({ 'Content-Type': 'text/plain' })
  for (const name of ['User-Agent', 'Accept-Language', 'Referer']) {
    const value = request.headers.get(name)
    if (value) headers.set(name, value)
  }
  // Cloudflare replaces CF-Connecting-IP on the way out; Plausible reads this one first.
  headers.set('X-Plausible-IP', request.headers.get('CF-Connecting-IP') ?? '')
  const answer = await fetch(`${plausible}/api/event`, { method: 'POST', headers, body: await request.text() })
  const dropped = answer.headers.get('X-Plausible-Dropped')
  return new Response(answer.body, { status: answer.status, headers: dropped ? { 'X-Plausible-Dropped': dropped } : {} })
}

// Only "/" and "/s/" come here (see _routes.json). "/" answers with the page in
// the browser's language. /en/, /fr/ and /es/ are plain files.
export default {
  async fetch(request, env) {
    const url = new URL(request.url)
    if (url.pathname === '/s/main.js') return script()
    if (url.pathname === '/s/send' && request.method === 'POST') return send(request)
    if (url.pathname !== '/') return env.ASSETS.fetch(request)
    url.pathname = `/${pick(request.headers.get('Accept-Language'))}/`
    const page = await env.ASSETS.fetch(new Request(url, request))
    const response = new Response(page.body, page)
    response.headers.set('Vary', 'Accept-Language')
    response.headers.set('Cache-Control', 'private, no-cache')
    return response
  },
}
