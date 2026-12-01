# CurseForge integration — requirements and status (0.1.0-dev.6)

**Status: disabled.** TUI MC Launcher has no CurseForge API key and does not use
anyone else's. No CurseForge request is ever made.

## Official requirements (researched 2026-11-29)

- API: `https://api.curseforge.com/v1/...`, authenticated with the
  `x-api-key` header ([REST API docs](https://docs.curseforge.com/rest-api/)).
- Keys for third-party tools are requested through the form linked from the
  docs ("If you're running a 3rd party modding service... apply for a key").
  Overwolf reviews the request and issues a key by e-mail. The CurseForge for
  Studios console is for game developers, and the docs warn that unrequested
  non-developer accounts are deleted.
- [3rd-Party API Terms](https://support.curseforge.com/support/solutions/articles/9000207405)
  (modified 2024-08-14):
  - §2.2: a key is non-transferable and must not be disclosed to third parties.
  - §2.3: quotas are at Overwolf's discretion.
  - §3.1: no redistribution of the platform or API.
  - §3.1(e): no saving or caching of API data.
  - §8–9: termination, after which the key must be deleted.
- Mods expose `allowModDistribution`. When it is false or the download URL is
  empty, the author has blocked third-party distribution. The user must then
  download the file manually in a browser; launchers must not work around it.
- Since 2026 the CDN `edge.forgecdn.net/files/...` also requires the
  key, and returns 401 without one
  ([announcement](https://blog.curseforge.com/introducing-api-key-authentication-for-curseforge-file-downloads/)).
- Prism Launcher embeds its own key and states that derivative works must use
  their own. TUI MC Launcher therefore must not reuse it.

## What an approved integration needs

1. The owner applies for a key for TUI MC Launcher and accepts the terms.
2. The key is supplied at runtime (environment or user configuration, stored
   like other secrets). It is never committed or embedded in public binaries
   without CurseForge's explicit confirmation that this is allowed.
3. Before persisting any metadata cache, check it against §3.1(e).
4. Blocked mods are reported with their project page for manual download, and
   are never fetched from elsewhere silently.
5. A `CurseForge` type implementing `modrinth::ContentProvider` (search,
   project, versions, files with SHA-1 and Murmur2 fingerprints). The shared
   content engine, transactions and verified cache are already
   provider-independent.

Until then, `mod`, `modpack`, `shader` and `resourcepack` use Modrinth only.
