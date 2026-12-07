<h1 align="center">Sendit</h1>

<p align="center">Free, open-source, offline file, folder, and text sharing over your local network with zero accounts or servers.</p>

<p align="center">
  <img src="docs/screenshots/hero-showcase.png" alt="Sendit desktop and mobile apps in dark mode with a transfer queue" width="900">
</p>

## Download

> **Android upgrade from v0.1.0:** If you installed the v0.1.0 APK from GitHub, back up any Sendit app data you want to keep, then uninstall it before installing v0.1.1. This is a one-time reinstall because the signing key changed.

| Platform | Installer | Release |
| --- | --- | --- |
| macOS | Apple silicon `.dmg` | [Latest release](https://github.com/Kelvinn212/sendit/releases/latest) |
| Windows | x64 NSIS `.exe` | [Latest release](https://github.com/Kelvinn212/sendit/releases/latest) |
| Android | Signed arm64 `.apk` | [Latest release](https://github.com/Kelvinn212/sendit/releases/latest) |
| iOS | Unsigned arm64 `.ipa` for AltStore, SideStore, Sideloadly, or TrollStore on supported devices | [Latest release](https://github.com/Kelvinn212/sendit/releases/latest) |

## Gallery

<table>
  <tr>
    <th>Desktop light</th>
    <th>Desktop dark</th>
    <th>Mobile dark</th>
  </tr>
  <tr>
    <td><a href="docs/screenshots/desktop-light.png"><img src="docs/screenshots/desktop-light.png" alt="Sendit desktop app in light mode" width="300"></a></td>
    <td><a href="docs/screenshots/desktop-dark.png"><img src="docs/screenshots/desktop-dark.png" alt="Sendit desktop app in dark mode" width="300"></a></td>
    <td><a href="docs/screenshots/mobile-dark.png"><img src="docs/screenshots/mobile-dark.png" alt="Sendit mobile app in dark mode" width="165"></a></td>
  </tr>
</table>

## Features

- Discover nearby Sendit apps on the same Wi-Fi, Ethernet LAN, or hotspot using mDNS and UDP multicast.
- Send files, folders, and text directly from the native desktop or mobile app.
- Approve incoming transfers or enable auto-accept for trusted devices.
- Resume interrupted transfers from the last verified chunk while both apps stay open. SHA-256 checks verify file integrity.
- See progress and transfer history in a compact light or dark interface.

## Architecture

| Path | Responsibility |
| --- | --- |
| `src/` | React and TypeScript interface shared by the desktop and native mobile apps |
| `src-tauri/src/discovery.rs` | Signed peer announcements over mDNS and UDP multicast |
| `src-tauri/src/server.rs` | Axum peer transfer API and private loopback app control |
| `src-tauri/src/transfer.rs` | Streaming, approvals, resume, SHA-256 verification, and history |
| `src-tauri/mobile/` | Native file sharing, Android folder selection, and mobile network permissions |

## Build from source

Use Node.js 22.12 or later and a current stable Rust toolchain. Install your platform’s [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/), then run `npm ci` at the repository root.

### Desktop

```sh
npm run tauri dev
npm run tauri build
```

For individual installers, use `npm run tauri build -- --bundles dmg` on macOS or `npm run tauri build -- --bundles nsis` on Windows.

### Android

Install Java 17, Android SDK platforms 36 and 37.0, build-tools 37.0.0, and an NDK. Set `JAVA_HOME`, `ANDROID_HOME`, and `NDK_HOME` to your installed toolchain.

```sh
rustup target add aarch64-linux-android
npm run tauri android init
npm run tauri android dev
npm run tauri android build -- --apk --target aarch64
```

Allow local network access when prompted on Android 17. Sendit uses the system folder picker and sends selected directories as ZIP archives. [Android local network permission](https://developer.android.com/privacy-and-security/local-network-permission)

### iOS

Install Xcode, XcodeGen, CocoaPods, and libimobiledevice on macOS. Select a signing team in Xcode for physical-device development. Sendit requires iOS 15.4 or later. The system folder picker supports directory selection starting in [iOS 18.4](https://webkit.org/blog/16574/webkit-features-in-safari-18-4/#html).

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
rustup component add llvm-tools
npm run tauri ios init
npm run tauri ios dev
npm run tauri ios build -- --target aarch64 --no-sign --archive-only
```

### Verification and screenshots

```sh
npm run build
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
npx playwright install chromium
npm run screenshots
```

The capture script renders the Sendit interface at 2× with sample devices and transfers isolated to the Playwright session.

## Releases

Version tags publish all four installers together. To publish from an existing tag with the current workflow, run the [release workflow](.github/workflows/release.yml) from `main`, enter the tag in `release_tag`, and turn off `verify_android_only`.

Android releases require a persistent signing keystore. Keep an encrypted backup of the keystore, and reuse the same key and alias for every release. In GitHub **Settings → Secrets and variables → Actions**, set:

- Repository secrets: `ANDROID_KEYSTORE_BASE64`, `ANDROID_KEYSTORE_PASSWORD`, and `ANDROID_KEY_ALIAS`. Set `ANDROID_KEY_PASSWORD` only if the key password differs from the keystore password.
- Repository variable: `ANDROID_SIGNING_CERT_SHA256`, the SHA-256 certificate fingerprint for that alias. Read it with `keytool -list -v -keystore /path/to/sendit.keystore -alias YOUR_ALIAS` and copy the `SHA256` fingerprint. Never put the keystore or passwords in the repository or PR.

The release workflow stops instead of publishing if the key is missing or the APK signer does not match the configured fingerprint. The GitHub v0.1.0 Android APK was signed with a temporary key; users of that build need to uninstall it before installing the first APK signed with the permanent key. Back up any app data you want to keep before uninstalling. Future updates can install over that first permanently signed build when signed with the same key.

### Set up the Android key locally

If you don't already have a release keystore, create a password-protected key outside the checkout. Choose your password at the prompt and keep it in your password manager.

```sh
umask 077
keystore="$HOME/.sendit-signing/sendit-release.p12"
mkdir -p "$HOME/.sendit-signing"
keytool -genkeypair -storetype PKCS12 -keystore "$keystore" -alias sendit \
  -keyalg RSA -keysize 3072 -validity 10000 -dname 'CN=Sendit Release'
```

Back up that file securely before proceeding. For a new keystore with the `sendit` alias, you can then configure GitHub from a terminal where the GitHub CLI is signed in. If you already have a release keystore, use its path and alias instead of creating a new one. Do not replace previously configured secrets without confirming they are for the correct key.

```sh
repo=Kelvinn212/sendit
keystore="$HOME/.sendit-signing/sendit-release.p12"
base64 < "$keystore" | tr -d '\r\n' | gh secret set ANDROID_KEYSTORE_BASE64 -R "$repo"
printf '%s' sendit | gh secret set ANDROID_KEY_ALIAS -R "$repo"
gh secret set ANDROID_KEYSTORE_PASSWORD -R "$repo"
keytool -list -v -keystore "$keystore" -alias sendit
gh variable set ANDROID_SIGNING_CERT_SHA256 -R "$repo"
```

Enter the same keystore password and paste only the public `SHA256` fingerprint at the corresponding prompts. If reusing a keystore with a separate key password, set `ANDROID_KEY_PASSWORD` too.

### Verify without publishing

In GitHub **Actions → Release → Run workflow**, select the branch containing the workflow changes, enter `v0.1.0` as the existing tag, and leave `verify_android_only` checked. This builds a newly signed Android APK for validation, uploads it only as an Actions artifact, and skips GitHub Release publication. The original v0.1.0 release stays untouched. Use a new version tag for the next public release.

## License

[MIT](LICENSE)
