// Whether there is another release of this app to have. Not simply the newest:
// a client and a server work together only when they are of the same minor
// release, so what is offered is the newest one that fits the server.

export interface Release {
  tag_name: string
  draft: boolean
  prerelease: boolean
  assets: { name: string }[]
}

const RELEASES = 'https://api.github.com/repos/co3moz/aperio/releases?per_page=20'

type Version = [number, number, number]

function parse(text: string): Version | null {
  const found = /^v?(\d+)\.(\d+)\.(\d+)$/.exec(text)
  return found ? [Number(found[1]), Number(found[2]), Number(found[3])] : null
}

const isNewer = (a: Version, b: Version) =>
  a[0] !== b[0] ? a[0] > b[0] : a[1] !== b[1] ? a[1] > b[1] : a[2] > b[2]

const sameLine = (a: Version, b: Version) => a[0] === b[0] && a[1] === b[1]

/** The release to offer somebody who has `app` and uses a server of release
 *  `server`, which may not be known. */
export function pickUpdate(
  releases: Release[],
  app: string,
  server: string | null,
  hasApp: (release: Release) => boolean,
): string | null {
  const own = parse(app)
  if (!own) return null
  const line = parse(server ?? '') ?? own
  let best: Version | null = null
  for (const release of releases) {
    const version = parse(release.tag_name)
    if (!version || release.draft || release.prerelease || !hasApp(release)) continue
    if (sameLine(version, line) && (!best || isNewer(version, best))) best = version
  }
  if (!best || (sameLine(own, line) && !isNewer(best, own))) return null
  return best.join('.')
}

/** Whether a release comes with this app for the system this runs on. Those
 *  before there was one do not. */
const forThisSystem = ({ tag_name, assets }: Release) =>
  assets.some(({ name }) =>
    navigator.userAgent.includes('Windows')
      ? name === `Aperio_${tag_name.replace(/^v/, '')}_x64-setup.exe`
      : name.endsWith('.dmg'),
  )

export async function findUpdate(app: string, server: string | null): Promise<string | null> {
  const answer = await fetch(RELEASES, { headers: { accept: 'application/vnd.github+json' } })
  if (!answer.ok) return null
  return pickUpdate((await answer.json()) as Release[], app, server, forThisSystem)
}
