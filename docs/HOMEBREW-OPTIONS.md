# HomeBrew options strings and talkgroup linking

These notes cover how DMR masters on the binary HomeBrew/MMDVM path read the
`RPTO` options string. RedDV uses it to link and unlink static talkgroups
without transmitting. The code is in `crates/reddv-core/src/homebrew.rs`
(`TalkgroupOptions`, `HomebrewClient::set_options`, `HomebrewClient::reconnect`).
The findings come from public documentation and from reading server
behaviour. No third-party code was copied.

## Wire behaviour

- `RPTO` is 200 bytes, zero filled. Bytes 0–3 hold `RPTO`, 4–7 the repeater ID
  (big-endian) and 8 onward the ASCII options text, which leaves 192 bytes for
  the text. Surrounding double quotes are removed.
- RedDV sends `RPTO` right after the third `RPTACK`, even if the string is
  empty.
- On a FreeDMR (HBlink-derived) master, `RPTO` from a known peer is accepted
  in any connection state. The master answers `RPTACK` with the ID, strips
  trailing NULs, and stores the text for that system. It ignores text over
  255 bytes. An unknown peer gets `MSTNAK`.

## FreeDMR, SystemX, ADN Systems

SystemX and ADN Systems run FreeDMR-derived masters and share the dialect.

| Key | Meaning |
| --- | --- |
| `TS1=a,b` / `TS2=c,d` | Static talkgroups per slot. Missing or empty means no statics. Invalid or prohibited TGs are dropped silently. |
| `DIAL=n` | Default Dial-a-TG on TS2. `0` means none. |
| `TIMER=n` | Minutes before an idle dynamic TG times out. Each PTT resets it, and `0` means unlimited. |
| `VOICE=0\|1` | Voice identification every 15 minutes. |
| `SINGLE=0\|1` | Single mode: one TG per active slot. Sources disagree on the default and value polarity. |
| `LANG=xx_YY` | Announcement language. Unknown values are ignored. |
| `KEY=` | Options key. Once set, later `KEY` values must match. |

- **Format.** Pairs are `KEY=value` separated by `;`, and each pair should
  end with `;`. Keys are case-sensitive. Single and double quotes are removed.
  A pair without exactly one `=` is skipped. If a key repeats, the last one
  wins.
- **DMR+ keys are translated.** These include `StartRef`, `RelinkTime` (it
  overrides `TIMER`) and `TS1_1`…`TS1_9` (only when `TS1_1` is present).
  `UserLink` is discarded.
- **Live changes.** The master re-scans stored options periodically and
  applies only the differences. Statics that disappear are reset, and new
  ones become active. So sending a new `RPTO` while connected links or
  unlinks statics without keying up. I did not confirm how often the scan
  runs.
- **Clearing everything.** The re-scan skips a system whose options are
  empty. An empty string therefore leaves the old statics in place. RedDV
  always renders explicit `TS1=;TS2=;` so an "unlink all" takes effect.
- **Slots.** A simplex hotspot can only use TS2. RedDV's `RPTC` declares slots
  `4` (simplex), so statics belong on TS2. One TG cannot be static on both
  slots, and the builder moves it. A static TG should not also be used
  through Dial-a-TG.
- **In RedDV** the whole string is the *Options* field in Setup › DMR (one
  per network). The Talkgroups tab edits the statics in it.
- **Dynamic links** always need a transmission. Key a private call to the TG
  number to link, a private call to `4000` to unlink, or `5000` for status.
  TG 9 on TS2 carries Dial-a-TG traffic.

Sources:
[FreeDMR options calculator](http://www.freedmr.uk/freedmr/option-calculator-b.php),
[FreeDMR repeater options](https://www.freedmr.uk/freedmr/option-calculator-repeater-b.php),
[FreeDMR Dial-a-TG via TG9](https://www.freedmr.uk/index.php/linking-to-talk-groups-via-tg9/),
[FreeDMR Belgium options](http://freedmr.be/dmr/options.php),
[VK4PK FreeDMR FAQ](https://www.lyonscomputer.com.au/Digital-Modes/DMR/FreeDMR/FAQ/FAQ.html),
and the FreeDMR server sources on `gitlab.hacknix.net/hacknix/FreeDMR`
(`bridge_master.py` options handling, `hblink.py` `RPTO`, `RPTPING` and `RPTCL`
handling), read for behaviour only.

## DMR+ / IPSC2

| Key | Meaning |
| --- | --- |
| `StartRef=4xxx` | Reflector linked at logon. `4000` means none. |
| `RelinkTime=n` | Minutes until the start reflector is relinked after a manual change. |
| `UserLink=0\|1` | Whether users may change reflectors over RF. Sources word this differently. |
| `TS1_1`…`TS1_9`, `TS2_1`…`TS2_9` | Static talkgroups, at most nine per slot (18 per device). Unused entries are written as `0`. |

- The IPSC2 documentation says the options are sent to the server **each time
  the client logs on**. A mid-session `RPTO` is not documented to take
  effect. After `set_options`, RedDV's caller should use
  `HomebrewClient::reconnect`, which sends `RPTCL` and signs in again. See
  `Family::applies_live_options`.
- The string must end with `;`. Reflectors are unlinked by a private call to
  `4000`, or by keying another `4xxx` reflector if `UserLink=1`.

Sources:
[DMR+ options guide (FreeSTAR, adapted from the DMR+ wiki)](https://freestar.network/?p=6274),
[Pi-Star forum example strings](https://forum.pistar.uk/viewtopic.php?p=11558),
[DMR Plus North America](https://dmr-marc.net/FAQ/dmrplus-america.html),
[WPSD manual: DMR operation](https://manual.wpsd.radio/modes/dmr_operations/).

## TGIF

- TGIF (`tgif.network:62031`) publishes no options keys. Static talkgroups
  are set in TGIF Self Care, in separate TS1 and TS2 fields. Setting a slot
  to `4000` there disconnects it. Self Care also holds the per-user hotspot
  password.
- Dynamic links follow key-up, and keying a new TG drops the previous one.
  Reports on whether a private call to `4000` works are mixed.
- RedDV sends the configured options string unchanged. `Family::Tgif` has no
  dialect, so the UI should not offer no-TX linking for it.

Sources: [TGIF help](https://tgif.network/help.php),
[TGIF Self Care](http://tgif.network/selfcare.html),
[TGIF forum: 4000 disconnect](https://tgifnetwork.createaforum.com/tgif-general-questions/4000-disconnect/).

## XLX

- XLX modules are chosen by a private call to `4001`–`4026` (A–Z) and
  unlinked by `4000`. I found no options keys for module selection, so
  linking needs a transmission. I did not check whether xlxd reads `RPTO`
  at all.

## Open items

- How often FreeDMR re-scans options. This was not measured.
- Whether IPSC2 masters honour an `RPTO` after logon.
- The `SINGLE` default and value polarity, where sources disagree.
- Whether TGIF accepts any options keys.
