# meeeh

A small, fast account switcher for **Steam**, **Battle.net** and **Riot Games** on Windows.
One file, no installer, no account, no telemetry, no cloud.

## Download

Get `meeeh.exe` from the latest release on the
[Releases page](../../releases/latest) and run it. That is the only download you will ever need:
meeeh checks for new versions in the background, verifies their signature and updates itself.
Your accounts and settings stay in your own Windows profile and are never uploaded anywhere.

Windows may show a SmartScreen notice the first time, because the program is new and not code-signed
with a paid certificate. Choose **More info → Run anyway** if you trust this page.

## Features

- Switch Steam, Battle.net and Riot accounts in one click; favourites, search, drag to reorder.
- Riot sign-in details are encrypted on your PC (Windows DPAPI) and never shown or logged.
- **VALORANT crosshairs** (Riot Games page → Crosshairs): pro and community crosshairs with an exact
  preview drawn from each import code, one-click copy, favourites, search and your own codes.
- Custom background with Smart fit, Fill, Fit and Center, zoom, position, brightness, blur and darkness,
  previewed live. Custom app icon.
- Password-protected backups (AES-256).
- Automatic, signed updates (Settings → Updates) that can be turned off.

## How updates work

Each release contains `meeeh.exe` and a small `update.json` describing it (version, size, SHA-256),
signed with an ECDSA P-256 key. meeeh downloads the new version in the background, checks the
signature, size and hash, starts it once in a hidden self-test, and only then swaps it in. If anything
fails, the previous version is kept. The new version is used from the next start.

## Building from source

Requirements: Windows 10/11, [Rust](https://rustup.rs) (MSVC toolchain).

    cargo build --release

The program is `target\release\meeeh.exe`. `cargo test --release` runs the tests.
A build made this way has no update source; official releases are built by GitHub Actions
(`.github/workflows/release.yml`, see [RELEASING.md](RELEASING.md)).

## Crosshair sources

The built-in crosshair codes were copied verbatim from public pages (prosettings.net, pcgamesn.com,
dexerto.com, allthings.how) in December 2026; each entry in `src/crosshair.rs` names its source.
The code format follows the community documentation implemented by
[Crosshair-Bridge](https://github.com/spartytech/Crosshair-Bridge). VALORANT is a trademark of Riot Games;
meeeh is not affiliated with Riot Games, Valve or Blizzard.

## License

GPL-3.0 (see [LICENSE](LICENSE)). meeeh is based on ideas from the open-source TcNo Account Switcher.
