# Security policy

## Supported versions

1.0.0 is a source release awaiting Windows verification, not an audited stable release. Security reports are welcome.

## Reporting a vulnerability

Use GitHub's private vulnerability reporting feature when the repository owner enables it. Do not publish exploit details, credentials, cookies, tokens, private keys or personal data in public issues. If private reporting is not enabled, ask the maintainer for a private reporting channel without sharing sensitive details publicly.

Describe the version, affected component, impact and minimal redacted reproduction. There is no guaranteed response time or bounty.

## Boundaries

- SoundCloud credentials belong on official SoundCloud/provider pages, not in Rustsound forms.
- Legacy imported session tokens are sensitive and are stored using Windows DPAPI. DPAPI does not protect against malware running as the same Windows user.
- Do not commit credentials for SoundCloud, Last.fm, ListenBrainz, proxies, GitHub or private release-signing keys.
- Automatic update signature verification must remain enabled for configured builds. Network updates are unavailable in unconfigured builds.
- This project depends on external APIs and optionally downloads external ASR components. Review dependencies, download sources, hashes, local logs, secret storage and service terms before distribution.
