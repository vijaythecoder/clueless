# Releasing Clueless

Releases of the desktop app come from `release-desktop.yml`. It builds the Tauri app in `desktop-prototype/`, signs it with the Developer ID certificate, notarizes it with Apple, and uploads it to a **draft** GitHub release.

The old NativePHP app (`release.yml`) no longer releases on every push to `main`. Run it by hand from the Actions tab only if you need to rebuild a v1 release.

## Cut a release

1. Set the new version in `desktop-prototype/src-tauri/tauri.conf.json`, for example `2.0.0`.
2. Commit and push to `main`.
3. Tag the commit and push the tag. The tag must be `v` followed by that version:

   ```bash
   git tag v2.0.0
   git push origin v2.0.0
   ```

4. When the workflow finishes, open the draft release, check the notes and the files, then publish it.

You can also start the workflow from the Actions tab. It uses the version in `tauri.conf.json`.

## What the release contains

| File | Purpose |
|---|---|
| `Clueless_<version>_aarch64.dmg` | What people download and install |
| `Clueless_<version>_aarch64.app.tar.gz` | The signed update the app downloads |
| `latest.json` | Tells installed apps which version is newest |

Builds are for Apple silicon on macOS 15 or later. Intel Macs aren't built yet.

## Auto-update

Release builds check `releases/latest/download/latest.json` when they start. If a newer version is published, they download it in the background, check its signature against the public key in `tauri.conf.json`, and show **Restart to update** in the top bar. A draft release isn't visible to apps until you publish it.

The update signing key was generated with:

```bash
npx @tauri-apps/cli signer generate -w ~/.tauri/clueless-updater.key
```

Keep the private key safe. If it's lost, installed apps can't verify new updates, and users have to download the next version by hand.

## Required secrets

| Secret | What it is |
|---|---|
| `NATIVEPHP_CERTIFICATE_BASE64` | Developer ID Application certificate and key, as a base64-encoded `.p12` |
| `NATIVEPHP_CERTIFICATE_PASSWORD` | Password of that `.p12` |
| `NATIVEPHP_APPLE_ID` | Apple ID used for notarization |
| `NATIVEPHP_APPLE_ID_PASS` | App-specific password for that Apple ID |
| `NATIVEPHP_APPLE_TEAM_ID` | Apple Developer team ID |
| `TAURI_SIGNING_PRIVATE_KEY` | Contents of `~/.tauri/clueless-updater.key` |
| `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | Password of that key; leave it empty if the key has none |

To export the certificate as base64:

```bash
security export -t identities -f pkcs12 -o cert.p12
base64 -i cert.p12 -o cert.txt
```

## Build a release locally

```bash
cd desktop-prototype
APPLE_SIGNING_IDENTITY="Developer ID Application: Your Name (TEAMID)" ./build-local.sh --release
```

Add `APPLE_ID`, `APPLE_PASSWORD` and `APPLE_TEAM_ID` to notarize, and `TAURI_SIGNING_PRIVATE_KEY` to build the update files. Without `--release`, the script makes an unsigned debug build for development.
