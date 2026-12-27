// Runs in <head>, so the right download button is there from the first paint.
{
  const ua = navigator.userAgent
  const apple = /Mac|iPhone|iPad/.test(ua)
  const touch = /iPhone|iPad/.test(ua) || navigator.maxTouchPoints > 1
  const system = /Android/.test(ua) ? 'android'
    : /Windows/.test(ua) ? 'windows'
    : apple ? (touch ? '' : 'mac')
    : /Linux/.test(ua) ? 'linux' : ''
  if (system) document.documentElement.dataset.system = system
}
