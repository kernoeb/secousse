// Points the download links at the latest release's files. Without it, or
// when GitHub does not answer, they lead to the release's page.
const systems = {
  mac: { name: 'macOS', file: /^Secousse-.*-macos-arm64\.dmg$/, note: 'For Apple silicon, macOS 14 or later.' },
  windows: { name: 'Windows', file: /^Secousse-.*-windows-x64-setup\.exe$/, note: 'For Windows 10 and 11.' },
  android: { name: 'Android', file: /^Secousse-.*-android-aarch64\.apk$/, note: 'For Android 8 or later.' },
  linux: { name: 'Linux', file: /^secousse_.*_amd64\.deb$/, note: 'For Ubuntu 24.04 or later.' },
}

function visitor() {
  const ua = navigator.userAgent
  if (/Android/.test(ua)) return 'android'
  if (/iPhone|iPad/.test(ua) || (/Mac/.test(ua) && navigator.maxTouchPoints > 1)) return null
  if (/Windows/.test(ua)) return 'windows'
  if (/Mac/.test(ua)) return 'mac'
  if (/Linux/.test(ua)) return 'linux'
  return null
}

const mine = visitor()
const main = document.getElementById('main')
const note = document.getElementById('note')
if (mine) {
  main.textContent = `Download for ${systems[mine].name}`
  note.textContent = `${systems[mine].note} `
  const others = document.createElement('a')
  others.href = '#install'
  others.textContent = 'Other systems and how to install'
  note.append(others)
  document.getElementById(mine).classList.add('yours')
}

fetch('https://api.github.com/repos/kernoeb/secousse/releases/latest')
  .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
  .then(({ assets }) => {
    for (const [key, system] of Object.entries(systems)) {
      const asset = assets.find((a) => system.file.test(a.name))
      if (!asset) continue
      document.querySelector(`[data-file="${key}"]`).href = asset.browser_download_url
      if (key === mine) main.href = asset.browser_download_url
    }
  })
  .catch(() => {})
