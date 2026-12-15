//! Resources embedded in meeeh.exe. Nothing here may contain user data.

/// The original artwork, embedded byte-for-byte (personal builds only).
#[cfg(feature = "personal-background")]
pub const BACKGROUND_PNG: Option<&[u8]> = Some(include_bytes!("../assets/background.png"));
#[cfg(not(feature = "personal-background"))]
pub const BACKGROUND_PNG: Option<&[u8]> = None;

/// Steam mark used on the Steam card and page (white on transparent, 512 px).
pub const STEAM_LOGO_PNG: &[u8] = include_bytes!("../assets/steam-logo.png");
#[allow(dead_code)]
pub const STEAM_SVG: &str = include_str!("../assets/icons/steam.svg");
pub const BATTLENET_SVG: &str = include_str!("../assets/icons/battlenet.svg");
pub const RIOT_SVG: &str = include_str!("../assets/icons/riot.svg");

/// Extracts the first `d="..."` path attribute from a single-path SVG.
pub fn svg_path_data(svg: &str) -> &str {
    let start = svg.find(" d=\"").map(|i| i + 4).unwrap_or(0);
    let end = svg[start..].find('"').map(|i| start + i).unwrap_or(start);
    &svg[start..end]
}

/// GPL-3.0 text, shown in Settings > Licenses.
pub const LICENSE_TEXT: &str = include_str!("../LICENSE");

pub const NOTICES: &str = "meeeh \u{2014} a lightweight account switcher for Steam, Battle.net and Riot Games.\n\
Copyright (C) 2026 meeeh contributors.\n\n\
meeeh is free software: you can redistribute it and/or modify it under the terms of the GNU General Public License \
version 3 as published by the Free Software Foundation. It is distributed WITHOUT ANY WARRANTY. If you give this program \
to someone else, you must also offer them its complete source code under the same license.\n\n\
Third-party notices\n\
\u{2022} TcNo Account Switcher \u{2014} (C) TechNobo (Wesley Pyburn), GPL-3.0. meeeh's account-switching approach is informed by \
this project, and the Battle.net and Riot Games outline icons come from it.\n\
\u{2022} windows-rs (Microsoft) \u{2014} MIT or Apache-2.0.\n\
\u{2022} serde and serde_json \u{2014} MIT or Apache-2.0.\n\
\u{2022} Steam, Battle.net and Riot Games are trademarks of their respective owners. meeeh is not affiliated with them.\n\n\
Privacy\n\
meeeh has no telemetry and no cloud features. Everything stays in %LOCALAPPDATA%\\meeeh on this PC. \
Riot sign-in details are encrypted with Windows DPAPI; backups are encrypted with AES-256-GCM.\n";

#[cfg(feature = "personal-background")]
pub const ARTWORK_NOTICE: &str = "Background artwork: personal build. The artwork is not covered by the GPL and must not be redistributed.\n\n";
#[cfg(not(feature = "personal-background"))]
pub const ARTWORK_NOTICE: &str = "";
