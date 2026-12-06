# Link announcement voice prompts (en_GB)

The British English D-STAR prompt recording.

`en_gb.ambe`: prerecorded D-STAR AMBE 3600×2400 prompts, the source of
`en_gb.pcm`, and sent as AMBE to a D-STAR modem so the radio says it. The file is the ASCII marker
`AMBE` followed by 2,444 nine-byte frames (20 ms each).
SHA-256 `0ed9c1317e4e222597d28f293bed91c43b529aefae75dbb2385d69521209a569`.

`en_GB.indx`: the bank's clip index (name, start frame, frame count). The `CLIPS` table in
`crates/reddv-core/src/announce.rs` is built from it.

`en_gb.pcm`: the same prompts as 8 kHz PCM, played on the speaker for the
local "Linked to …" / "Not linked" announcements in every mode except DMR. Only the clips RedDV uses are kept: the ASCII marker `RPCM`,
then the 40 clips in the order of `CLIPS` (1,283 frames of
160 signed 16-bit little-endian samples). It was made from `en_gb.ambe`
by decoding the whole bank in order through a ThumbDV (AMBE-3000 chip):
`cargo run -p reddv-core --example voice_to_pcm -- --serial PORT 460800 assets/voice/en_gb.ambe assets/voice/en_gb.pcm`.
SHA-256 `ff49b232d291f6aa9bc8bf2b7a17e93c7ba6d2f1606ffabd08536b4e12b30897`.

Packaging: ship both as `voice\en_gb.pcm` and `voice\en_gb.ambe` beside `reddv.exe`. A copy in
`%LOCALAPPDATA%\RedDV\voice\` (the data folder) takes precedence. If neither exists, links work as
normal without announcements.
