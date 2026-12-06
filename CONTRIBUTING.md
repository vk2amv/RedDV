# Contributing to RedDV

Thank you for helping. Bug reports, testing on real radios and networks, translations and code are all welcome.

## Reporting a problem

Open an issue. Say:

- what you did;
- what you expected;
- what happened instead.

Also give your RedDV version (About › About RedDV), your operating system, your vocoder hardware, and the mode and network. Logs help. Remove passwords, API keys and hotspot passwords from them first.

## Before your first pull request: the CLA

RedDV accepts contributions only under the [RedDV Contributor License Agreement](CLA.md). You keep the copyright in your work. You give the Owner a broad licence to it, including the right to release it under other licences later. That keeps the Project free to change its licence without having to find every past contributor.

To agree, add a row for yourself to [CLA-SIGNATURES.md](CLA-SIGNATURES.md) in your first pull request, in a commit you author. If your employer may own what you write, read section 6.3 of the CLA first. Companies use the [corporate agreement](CLA-CORPORATE.md).

Pull requests whose commit authors are not listed are not merged. The check is `tools/check_cla.py origin/master`.

## Rules for code

- **Original work only.** Do not copy code from other projects, including other digital voice software, even where its licence would allow it. Reading public protocol documentation is fine. Decompiling or disassembling other programs is not.
- **Licence notice.** Every source file starts with the CPAL notice. Copy it from any existing file into each new file, and add your name to its `Contributor(s):` line if you like. A test checks this.
- **No new dependency without asking.** Open an issue first. Dependencies must use a permissive licence (MIT, Apache-2.0, BSD, ISC, Zlib or similar) or MPL-2.0. GPL and LGPL code cannot be included.
- **Keep the attribution.** Do not remove or hide the copyright line in the status bar, About, the Data manager or the browser console.
- **Tests and checks.** `cargo test --workspace` and `cargo clippy --workspace --all-targets` must pass.
- **Decisions.** Behaviour changes that settle a question get a row in `docs/DECISIONS.md`.

## Transmitting

Never test on public talkgroups, reflectors or repeaters. Use parrot or echo services (for example BrandMeister talkgroup 9990), and keep tests short.
