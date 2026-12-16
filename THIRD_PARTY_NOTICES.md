# Third-party notices and distribution checklist

Rustsound-authored code: GPL-3.0-only. See LICENSE and COPYRIGHT. Third-party dependencies and assets are not relicensed by this declaration.

## Optional fonts

The supplied original archive contained Inter, Manrope and Onest TTF files. Their metadata identifies the following copyright holders; the public candidate omits these binary fonts, and builds without them by using system/default fonts. If distributing them in future, obtain the exact upstream license and copyright notice for each file and ship these notices under the SIL Open Font License 1.1 terms. Do not claim ownership of them.

- Inter — Copyright 2016 The Inter Project Authors (https://github.com/rsms/inter).
- Manrope — Copyright 2019 The Manrope Project Authors (https://github.com/googlefonts/manrope).
- Onest — Copyright 2021 The Onest Project Authors (https://github.com/simpals/onest).
- OFL: https://openfontlicense.org/

Windows Segoe UI is loaded from the user's own Windows installation, not distributed here.

## Rust dependencies and other assets

Dependency versions are recorded in Cargo.lock. Before a binary release, inspect all direct/transitive dependency licenses (for example via cargo metadata and a license-audit tool), verify compatibility and include required license texts and attribution in the release. A complete dependency license audit was not performed. Verify authorship and redistribution rights for supplied logos and icons. SoundCloud and provider trademarks belong to their owners. No affiliation is implied. Optional external ASR binaries/models have their own licensing obligations; verify upstream before redistributing. No external ASR binary/model is bundled here.
