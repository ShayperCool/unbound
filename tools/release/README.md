# Release Unbound and Unbound Hub

Both products live in [Unbound Releases](https://github.com/ShayperCool/unbound/releases).
The engine version comes from the workspace manifest and the Hub version comes from
`crates/unbound-hub/Cargo.toml`. Use stable, three-part versions for both products.

| Tag | Draft contents | Latest |
| --- | --- | --- |
| `vX.Y.Z` | Engine with adjacent Hub, separate Hub archives and available player templates | Yes |
| `hub-vX.Y.Z` | Only versioned Hub archives | No |

Each draft includes SHA-256 checksums and a signed receipt covering all Hub and engine
archives. A normal engine release reuses the current compatible stable Hub from the signed
catalog. The first engine release can build both products if the catalog branch does not yet
exist. An invalid signature, incomplete platform set or failed download stops packaging.

## Configure trust before tagging

Create two independent Ed25519 key pairs with a trusted key manager, one for this repository
and one for [Unbound Packages](https://github.com/ShayperCool/unbound-packages). Keep backups
offline. Use standard base64 of the raw 32 bytes for each public key and private seed.

- Set repository variables `UNBOUND_CATALOG_PUBLIC_KEY` and `UNBOUND_PACKAGES_PUBLIC_KEY` in
  Unbound. The Hub embeds them at compile time. Local builds can set the same environment
  variables to enable downloads.
- Set `CATALOG_SIGNING_KEY` in the protected `release` environment to **this repository's**
  private seed. The package repository uses its own environment and seed. Restrict deployment
  to trusted release tags and maintainers, require review and protect the `catalog` branch.
  Allow the catalog workflow to create and fast-forward that branch.
- A key change requires a trust migration plan for already installed clients. Keep using the
  existing keys for routine releases.

Run `python3 -m pip install cryptography==46.0.5` in a virtual environment to test signing.
Run `python3 -B -m unittest discover -s tools/release` and
`python3 -B tools/release/check_sparse_checkout.py`. The catalog tests use temporary
keys, a local Git repository and synthetic archives. The manual release workflow builds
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

After publication, the catalog workflow verifies the receipt signature, downloads each public
archive, checks the exact size and digest and preserves existing entries for both products.
It refuses to replace an existing version with different bytes. It writes the signed JSON
document to [catalog/index.json](https://raw.githubusercontent.com/ShayperCool/unbound/catalog/index.json).
Signing covers the UTF-8 JSON payload before base64 encoding. The envelope contains
`payload` and `signature`. Stable versions are ordered by semantic version within each
platform and compatible Hub protocol.

If an asset is still propagating, two releases race or publication used a workflow token,
run **Update release catalog** manually with the published tag. Check the three engine
archive and checksum URLs under `releases/latest/download` and confirm the new version
appears after checking for updates in the installed Hub.
