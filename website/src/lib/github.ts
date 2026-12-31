import { useEffect, useState } from 'react'

const REPO = 'SimoHypers/limusic'
export const REPO_URL = `https://github.com/${REPO}`
export const RELEASES_URL = `${REPO_URL}/releases/latest`
const ANDROID_REPO = 'SimoHypers/limusic-android'
export const ANDROID_REPO_URL = `https://github.com/${ANDROID_REPO}`
export const ANDROID_RELEASES_URL = `${ANDROID_REPO_URL}/releases/latest`

export interface RepoInfo {
  version: string | null
  stars: number | null
  deb: string | null
  rpm: string | null
  appimage: string | null
  arm: boolean
  exe: string | null
  portable: string | null
  dmg: string | null
  androidVersion: string | null
  apk: string | null
  apk32: string | null
  apkUniversal: string | null
}

const empty: RepoInfo = {
  version: null,
  stars: null,
  deb: null,
  rpm: null,
  appimage: null,
  arm: false,
  exe: null,
  portable: null,
  dmg: null,
  androidVersion: null,
  apk: null,
  apk32: null,
  apkUniversal: null,
}

/* Fetches the latest desktop and Android releases + star count once on mount. Everything degrades to the
   GitHub releases page if the API is unreachable or rate-limited. */
export function useGitHub(): RepoInfo {
  const [info, setInfo] = useState<RepoInfo>(empty)

  useEffect(() => {
    const find = (assets: { name: string; browser_download_url: string }[], test: (n: string) => boolean) =>
      assets.find(a => test(a.name))?.browser_download_url ?? null

    fetch(`https://api.github.com/repos/${REPO}/releases/latest`)
      .then(r => (r.ok ? r.json() : Promise.reject()))
      .then(d =>
        setInfo(prev => ({
          ...prev,
          version: d.tag_name,
          // By machine, not by extension alone: a release has each Linux file for x86_64 and for ARM.
          deb: find(d.assets, n => n.endsWith('_amd64.deb')),
          rpm: find(d.assets, n => n.endsWith('.x86_64.rpm')),
          appimage: find(d.assets, n => n.endsWith('_amd64.AppImage')),
          arm: find(d.assets, n => n.endsWith('_aarch64.AppImage')) !== null,
          exe: find(d.assets, n => n.endsWith('-setup.exe')),
          portable: find(d.assets, n => n.endsWith('-portable.zip')),
          dmg: find(d.assets, n => n.endsWith('_aarch64.dmg')),
        })),
      )
      .catch(() => {})

    fetch(`https://api.github.com/repos/${ANDROID_REPO}/releases/latest`)
      .then(r => (r.ok ? r.json() : Promise.reject()))
      .then(d =>
        setInfo(prev => ({
          ...prev,
          androidVersion: d.tag_name,
          apk: find(d.assets, n => n.endsWith('-arm64-v8a.apk')),
          apk32: find(d.assets, n => n.endsWith('-armeabi-v7a.apk')),
          apkUniversal: find(d.assets, n => n.endsWith('-universal.apk')),
        })),
      )
      .catch(() => {})

    fetch(`https://api.github.com/repos/${REPO}`)
      .then(r => (r.ok ? r.json() : Promise.reject()))
      .then(d => setInfo(prev => ({ ...prev, stars: d.stargazers_count })))
      .catch(() => {})
  }, [])

  return info
}

export type OS = 'linux' | 'windows' | 'mac' | 'android'

export function detectOS(): OS {
  const ua = navigator.userAgent
  // Before Linux: every Android user agent also says "Linux".
  if (/Android/i.test(ua)) return 'android'
  if (/Windows/i.test(ua)) return 'windows'
  if (/Mac/i.test(ua)) return 'mac'
  return 'linux'
}
