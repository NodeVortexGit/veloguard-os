# VeloGuardOS release signing

The updater **refuses any `veloguard` update whose manifest isn't signed by the
pinned key** in this directory (`veloguard-release.pem`). The private key never
lives in the repo or on user machines — only on your offline/release signer.

## One-time: create the release keypair

```bash
# private key — keep OFFLINE, never commit, never ship
openssl ecparam -name prime256v1 -genkey -noout -out veloguard-release.key
# public key — this is what ships in veloguard/keys/veloguard-release.pem
openssl ec -in veloguard-release.key -pubout -out veloguard-release.pem
```

## Per release: sign the manifest

```bash
# manifest.json names the release: VeloGuard's commit, the kernel package + sha256
openssl dgst -sha256 -sign veloguard-release.key \
    -out manifest.json.sig manifest.json
# publish manifest.json + manifest.json.sig (and the kernel package, if new)
```

## Manifest format

```json
{
  "veloguard": {
    "version": "0.2.0",
    "commit": "<the full 40-hex git commit of the release>"
  },
  "kernel": {
    "version": "7.2.11",
    "base_tag": "v7.2.11",
    "package": "linux-veloguard-7.2.11-1-x86_64.pkg.tar.zst",
    "artifact": "https://github.com/NodeVortexGit/veloguard-os/releases/latest/download/linux-veloguard-7.2.11-1-x86_64.pkg.tar.zst",
    "sha256": "<sha256 of the kernel package>",
    "headers": {
      "package": "linux-veloguard-headers-7.2.11-1-x86_64.pkg.tar.zst",
      "artifact": "https://github.com/NodeVortexGit/veloguard-os/releases/latest/download/linux-veloguard-headers-7.2.11-1-x86_64.pkg.tar.zst",
      "sha256": "<sha256 of the headers package>"
    }
  }
}
```

The `kernel` block is what CI writes to `out/kernel-manifest.json` — paste it
in verbatim. **One kernel per architecture:** with an ARM build, `kernel` holds
a block per architecture, keyed as package names spell it —
`"kernel": {"x86_64": {…the block above…}, "aarch64": {…}}` — and each machine
is only ever offered its own (`updater.kernel_block()`; a package whose file
name says another architecture is refused too). A single block, as above and in
every manifest before ARM, is the x86_64 kernel. `headers` is optional (older manifests without it still work) but
without it DKMS drivers (nvidia, broadcom-wl) can't build for the new kernel.
The updater refuses a manifest whose kernel `version` is older than the one
installed (anti-rollback), so a stale or replayed signed manifest can't
downgrade users.

`commit` is what `veloguard-update` deploys: installed systems fetch that
exact commit from the repository and refuse one that doesn't descend from what
they run (a manifest without it offers no VeloGuard update). Publishing a release is: push, put the commit in the manifest, sign:

```bash
git rev-parse HEAD                       # → "veloguard": {"commit": "…"}
openssl dgst -sha256 -sign veloguard-release.key -out manifest.json.sig manifest.json
git add manifest.json manifest.json.sig && git commit -m "release 0.2.0" && git push
```

(The manifest commit is a later commit than the release it names — that's
fine: the manifest names the release, it isn't part of it.)

The manifest is the root of trust: it's signed, and it carries the release's
commit hash (which pins every VeloGuard file) and the kernel package's sha256,
so both are trusted transitively. Rotate the key by shipping a new
public key in a signed `veloguard` update (key continuity).
