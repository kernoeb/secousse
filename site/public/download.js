// Points the download links at the latest release's files. When GitHub does
// not answer, they keep leading to the release's page.
const files = {
  mac: /^Secousse-.*-macos-arm64\.dmg$/,
  windows: /^Secousse-.*-windows-x64-setup\.exe$/,
  android: /^Secousse-.*-android-aarch64\.apk$/,
  linux: /^secousse_.*_amd64\.deb$/,
}

fetch('https://api.github.com/repos/kernoeb/secousse/releases/latest')
  .then((r) => (r.ok ? r.json() : Promise.reject(r.status)))
  .then(({ assets }) => {
    for (const [system, file] of Object.entries(files)) {
      const asset = assets.find((a) => file.test(a.name))
      if (!asset) continue
      for (const link of document.querySelectorAll(`[data-file="${system}"]`)) link.href = asset.browser_download_url
    }
  })
  .catch(() => {})
