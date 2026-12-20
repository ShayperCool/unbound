# Release Unbound and Unbound Hub

Both products live in [Unbound Releases](https://github.com/ShayperCool/unbound/releases).
The engine version comes from the workspace manifest and the Hub version comes from
`crates/unbound-hub/Cargo.toml`. Use stable, three-part versions for both products.

| Tag | Draft contents | Latest |
| --- | --- | --- |
| `vX.Y.Z` | Engine with adjacent Hub, separate Hub archives and available player templates | Yes |
| `hub-vX.Y.Z` | Only versioned Hub archives | No |

Each draft includes SHA-256 checksums and a receipt covering all Hub and engine
archives. A normal engine release reuses the current compatible stable Hub from the release
catalog. The first engine release can build both products if the catalog branch does not yet
exist. An invalid catalog, incomplete platform set or failed download stops packaging.

## Configure release access

Restrict the `release` environment to trusted release tags and maintainers, require review
and protect the `catalog` branch. Allow the catalog workflow to create and fast-forward it.
The Hub fetches the public JSON index over HTTPS. Each release entry points to a GitHub
asset at a version-specific tag and records its size and SHA-256 digest. Enable immutable
releases in the repository settings. Protect repository access carefully because anyone
who can replace both the archive and its expected checksum controls the update.

Run `python3 -B -m unittest discover -s tools/release` and
`python3 -B tools/release/check_sparse_checkout.py`. The catalog tests use a temporary
Git repository and synthetic archives. The manual release workflow builds
workflow artifacts without creating a public release.

## Verify and publish

Push the matching tag from reviewed source. The release workflow creates a **draft** only.
Download the draft assets and verify checksums and unpacked binaries on Linux x86_64,
Windows x86_64 and macOS arm64. Test Hub startup, native folder selection, consent, project
opening and failure recovery. Exercise editor and player startup on a private copy of
[the showcase](https://github.com/ShayperCool/unbound-showcase) on all three platforms
before publishing. Check platform signatures and the Windows smoke job where applicable.

For an engine release mark it Latest. For a Hub-only release leave **Set as the latest
release** off. With the Releases API, publish a Hub draft with `draft: false` and
`make_latest: "false"`. This keeps `install.sh` pointing at engine archives.

After publication, the catalog workflow checks the receipt, downloads each public
archive, checks the exact size and digest and preserves existing entries for both products.
It refuses to replace an existing version with different bytes. It writes the JSON
document to [catalog/index.json](https://raw.githubusercontent.com/ShayperCool/unbound/catalog/index.json).
Stable versions are ordered by semantic version within each
platform and compatible Hub protocol.

If an asset is still propagating, two releases race or publication used a workflow token,
run **Update release catalog** manually with the published tag. Check the three engine
archive and checksum URLs under `releases/latest/download` and confirm the new version
appears after checking for updates in the installed Hub.
