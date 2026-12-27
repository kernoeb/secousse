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

// Only "/" comes here (see _routes.json): it answers with the page in the
// browser's language. /en/, /fr/ and /es/ are plain files.
export default {
  async fetch(request, env) {
    const url = new URL(request.url)
    if (url.pathname !== '/') return env.ASSETS.fetch(request)
    url.pathname = `/${pick(request.headers.get('Accept-Language'))}/`
    const page = await env.ASSETS.fetch(new Request(url, request))
    const response = new Response(page.body, page)
    response.headers.set('Vary', 'Accept-Language')
    response.headers.set('Cache-Control', 'private, no-cache')
    return response
  },
}
