# Yapfast for PS5

Yapfast as a native PS5 app with a **background voice payload**: join a call in
the app, close it, start a game, and the daemon keeps the voice connection and
the sound running in the background.

The upstream project is [yapfast/yapfast](https://github.com/yapfast/yapfast)
(GPL-3.0-or-later): a native Discord client in Rust. This repository is the PS5
port: a Rust payload daemon with a real Discord voice engine, a native title,
the IPC between them, and one GitHub Actions workflow that builds everything.

## Architecture

```
+---------------------------+        TCP 127.0.0.1:17777        +---------------------------+
|  Native PS5 title         | <-------------------------------> |  yapvoice-daemon (ELF)    |
|  PPSA19999, Games shelf   |        line protocol, token       |  started via elfldr       |
|  libSceVideoOut + Pad     |                                   |  survives app close/game  |
|  opens the microphone     | -- mic frames (when open) ------> |  Discord text + voice     |
+---------------------------+                                   +---------------------------+
            |                                                               |
            | app connects; daemon listens and is started separately        |  Discord
            +---------------------------------------------------------------+  gateway + voice
```

Why this split:

- The title only connects to the daemon; the **daemon listens** for that
  connection and owns the Discord session and the call.
- A payload started through an ELF loader is its own process. Closing the app or
  launching a game does not stop it; the voice connection and the sound stay up.
- Start the daemon separately through the payload manager or the ELF loader on
  port 9021; the app only connects to it.

## Status

| Part | State |
| --- | --- |
| IPC protocol (`crates/yapvoice-proto`) | Done, host-tested |
| Daemon lifecycle, auth, call state, mute/deafen, reconnect (`crates/yapvoice-daemon`) | Done, runs on hardware |
| PS5 ELF build (Rust `std` + tokio, ps5-payload-sdk) | Built and running on hardware |
| Native title, controller UI, daemon IPC (`app/`) | Own anti-aliased renderer, Inter font, Twemoji; running on hardware |
| On-screen keyboard (QWERTZ, umlauts, symbols) for messages, edits, replies, token, e-mail and 2FA | Running on hardware |
| Call keeps running when the app closes | Host-tested (`call_survives_app_disconnect`); daemon stays up on hardware |
| Discord text client | E-mail/password or token login; live gateway session (zlib-stream) with servers and icons, categories, permission-filtered channels, DMs and group DMs, friends and requests, presences, unread and mention badges, typing, reactions, replies, edit/delete, pins, status, logout, notifications |
| **Discord voice engine** (`crates/yapvoice-daemon/src/voice/`) | **Built into the daemon**: gateway join, voice gateway v8, UDP, AES-GCM rtpsize, DAVE end-to-end encryption, libopus encode/decode, mix to the console's audio. Built and deployed; a real two-way call is not yet confirmed on hardware |
| Playing a call's sound from the background payload | Works on hardware (test tones played through the main audio port) |
| **Sending the microphone from the background payload** | **Blocked by the console** (`0x809b0081`); needs the app in the foreground — see "Microphone" below |
| Watching Go Live streams / sharing the PS5 screen | Not implemented |

## The voice engine

Yapfast's Discord voice path is its own Rust implementation, not libwebrtc,
which is what made this port realistic. It now lives in the daemon:

| File | Role |
| --- | --- |
| `crates/opus-ps5` | libopus 1.5.2 (float build, no SIMD) compiled with the target's C compiler, plus a small safe encoder/decoder wrapper. Round-trip tested on Linux and Windows. |
| `voice/discord.rs` | The engine: joins through the main gateway (op 4, then `VOICE_STATE_UPDATE` + `VOICE_SERVER_UPDATE`), connects to the voice gateway v8, discovers its address over UDP, seals RTP with `aead_aes256_gcm_rtpsize`, speaks DAVE, decodes everyone and mixes them into the console audio, encodes the microphone and sends it. DM calls ring the other side. |
| `voice/dave.rs` | DAVE end-to-end encryption, ported from upstream `dave.rs` (audio only), on the vendored `davey` 0.1.4 (`vendor/davey`, MIT, with Yapfast's stream-group patch). |
| `voice/rtp.rs` | RTP framing and the rtpsize transport encryption, audio only. |
| `voice/audio_io.rs` | Mixes all speakers into `libSceAudioOut`'s main port, and reads `libSceAudioIn` in 20 ms frames (when the console allows it). |

It is the default engine. Set `YAPVOICE_BACKEND=mock` to fall back to the old
simulated backend. DAVE's own log (MLS handshake, epochs) goes to
`/data/yapfast/yapvoice.log`.

## Microphone

The console only gives the microphone to the **foreground application**. A
background payload — which is what makes the call survive the app closing — is
refused by the audio system service with `0x809b0081`, and hardware testing
confirmed this holds for every user id, for the `Hq`/`Ex` open calls (which want
a 128-sample grain at 48 kHz, format 2), and even after raising the process's
kernel credentials (full caps, full attributes, every system `authid`). The
barrier is in the audio service's client check, not in credentials a payload can
change. Community projects (AnyPS5, AKENO, the PS5 payload SDK) report the same.

What this means for a call:

| | Background payload (app closed) | App in the foreground |
| --- | --- | --- |
| Hearing others | yes | yes |
| Sending the microphone | no (`0x809b0081`) | yes |

So the sound keeps playing while you game, but talking needs the app open. The
planned fix is a **microphone bridge**: the app (where the open succeeds) reads
`libSceAudioIn` and streams the frames to the daemon over the existing IPC
socket, so two-way voice works whenever the app is open. The daemon already
falls back to listen-only when it cannot open the microphone itself ("listening
only" in `yapvoice.log`).

## Build

Everything is built by one workflow:
[`.github/workflows/yapfast-ps5.yml`](.github/workflows/yapfast-ps5.yml), or on
a Linux box with the PS5 Payload SDK.

Locally, on Linux/WSL:

```bash
export PS5_PAYLOAD_SDK=/opt/ps5-payload-sdk   # SDK v0.45
bash scripts/build-daemon.sh        # -> target/x86_64-sie-ps5-std/release/yapvoice-daemon
bash scripts/prepare-app.sh
cd native-app && make app           # -> native-app/dist/PPSA19999/
```

`scripts/build-daemon.sh` installs the `nightly-2026-11-10` toolchain with
`rust-src`, then builds with `-Z build-std` for
`targets/x86_64-sie-ps5-std.json`. libopus is built from `crates/opus-ps5` by
`prospero-clang` (fortify off, as the PS5 libc has no `__memcpy_chk`).

The host daemon needs no PS5 SDK and runs the full voice engine except the PS5
audio I/O:

```bash
cargo run -p yapvoice-daemon            # ./yapfast-data
cargo test --workspace                  # opus round-trip, RTP, auth, call state
```

## Install on the console (firmware up to 13.60)

1. Build or download `PPSA19999/` (title folder) and `yapvoice-daemon.elf`.
2. With **kstuff** and **ShadowMountPlus** active, copy `PPSA19999/` to
   `/data/homebrew/` and let ShadowMountPlus register it. The app appears in the
   **Games** row.
3. Start `yapvoice-daemon.elf` through your payload manager or the ELF loader on
   port 9021 (`scripts/deploy-daemon.ps1`). Loading a newer ELF while one runs
   replaces it; the very first update from an older daemon needs a console
   restart.
4. Start the app. It connects to `127.0.0.1:17777` when the daemon is running;
   otherwise it opens with the daemon offline.
5. On the login screen, choose a way in:
   - **E-mail and password**: typed on the console's keyboard. A captcha opens
     on the phone through a QR code and simply repeats the request with the
     answer, so nothing runs out. Accounts with two-factor login then ask for
     the authenticator code or a backup code. The password is never logged or
     saved. From a new location Discord may first e-mail you to approve the
     login.
   - **Token**: a QR opens a local page for pasting a token; Discord checks it
     before it is saved. A copied token can sign the other session out.

   (QR login was removed: Discord kept invalidating the QR ticket while the
   captcha was being solved, code 20042, on every attempt.) Every login request
   carries the device fingerprint and cookies the web client uses, which makes
   captchas rarer. The daemon keeps the linked session in
   `/data/yapfast/discord-token` with owner-only access.

The app does not upload or start the daemon itself. The PLD Manager API's
`/loadpayload:{...}` route is for ELF payloads such as `yapvoice-daemon.elf`;
ShadowMountPlus registers and launches the native app.

## Using the app

The layout follows Discord's desktop client: server rail (with the Home button
for DMs and friends), channel or DM list, the conversation, and an "Active Now"
or profile panel on the right. The footer always shows what the buttons do.

| Button | Action |
| --- | --- |
| D-pad | Move between rail, list and messages; up/down selects |
| Cross | Open / select; on a voice channel: join. On a message: reactions, reply, mention, edit, delete, pins |
| Circle | Back / close (a call goes on) |
| Options | Write a message in the open channel |
| L1 / R1 | Previous / next server (Home first) |
| L2 / R2 | Previous / next channel or DM |
| Triangle | In a DM: start a call. In a call: back to the call screen; Triangle there leaves. Elsewhere: voice panel (last channel, join by ID) |
| Square | Mute / unmute while in a call |
| Right stick | Scroll the conversation; scrolling up loads older messages |
| R3 | Show / hide the right panel |
| Touchpad | Settings: status, panel, logout |

- Without a saved Discord login, the app opens on the login screen: e-mail and
  password, or token page.
- **Calls:** Cross on a voice channel joins it, and Triangle in a DM calls it;
  both open the full-screen call: a tile per person with a ring while they talk,
  a LIVE badge on anyone streaming, and buttons for mute, deafen, screen share
  and leave. Circle goes back to the chats while the call goes on (it shows in
  the channel list); Triangle opens the call again, and Triangle in it leaves.
- The call header shows "Voice connected" once the voice server is up, or
  "No audio yet" until then. Watching streams and sharing the PS5's screen are
  not implemented.
- If no microphone is found (no headset in the controller), the app says so: a
  red banner in the call and a notice when a headset is plugged in or out. The
  microphone can only be sent while the app is in the foreground (see above).
- With the gateway connected, messages, edits, reactions, typing, presences and
  voice members arrive live ("Live" chip in the header); otherwise the app falls
  back to polling. DMs and mentions show as an in-app toast while the app is open
  and as a PS5 notification while you play. Do Not Disturb silences both.
- Notifications follow your Discord notification settings like the phone app:
  per server, category and channel (All messages / Only @mentions / Nothing),
  mutes, suppressed @everyone and role mentions. Message requests and blocked
  users never notify.
- Timestamps use the console's time zone and 12/24-hour setting.
- The daemon remembers the last guild/channel (`/data/yapfast/config.txt`); the
  voice panel's "join last" works from then on. Calls persist when the app
  closes; set `keep_call_without_app=0` in `config.txt` to leave when the last
  app disconnects.

## Previewing the UI on a PC

The UI renders into a plain framebuffer, so it can be checked without a console.
This writes BMP screenshots of every screen into the given folder:

```sh
g++ -std=c++20 -O2 -Iapp/src app/src/yap_gfx.cpp app/src/yap_ui.cpp \
  app/preview/preview_client.cpp app/preview/preview_main.cpp -o yap-preview
./yap-preview preview
```

`scripts/gen-font.py` and `scripts/gen-emoji.py` regenerate the font and emoji
tables; their output is committed, so builds do not need them.

## Notes and limits

- Use a unique `titleId`/`contentId` before distributing; `PPSA19999` is the
  boilerplate's development identity.
- The icon and backgrounds are the boilerplate defaults until replaced in
  `native-app/sce_sys/`.
- App and daemon must match: protocol 2. An older daemon is reported in the app
  as "update the daemon".
- Fonts: [Inter](https://rsms.me/inter/) by Rasmus Andersson, SIL Open Font
  License 1.1 (`app/fonts/Inter-OFL.txt`). Emoji:
  [Twemoji](https://github.com/jdecked/twemoji), (c) Twitter, Inc and other
  contributors, CC-BY 4.0. libopus: Xiph.Org, BSD-3-Clause
  (`crates/opus-ps5/libopus/COPYING`). davey: Snazzah, MIT (`vendor/davey`).
- Third-party Discord clients are against Discord's ToS. The upstream README
  covers that risk; it applies here too.
- The CI package uses the Games category (0). Firmware/kstuff combinations
  differ; the Media-category metadata remains available in `app/sce_sys/param.json`.
