# Yapfast for PS5

Yapfast as a native PS5 app with a **background voice payload**: join a
call in the app, close it, start a game, and the call keeps running in the
payload.

The upstream project is [yapfast/yapfast](https://github.com/yapfast/yapfast)
(GPL-3.0-or-later): a native Discord client in Rust. This repository is the PS5
port: a Rust payload daemon, a native title, the IPC between them, and one
GitHub Actions workflow that builds everything.

## Architecture

```
+---------------------------+        TCP 127.0.0.1:17777        +---------------------------+
|  Native PS5 title         | <--------------------------------> |  yapvoice-daemon (ELF)    |
|  PPSA19999, Games shelf   |        line protocol, token        |  started via elfldr       |
|  libSceVideoOut + Pad     |                                    |  survives app close/game  |
|  client only (no listen)  |                                    |  voice backend stub      |
+---------------------------+                                    +---------------------------+
            |                                                                |
            | app connects only; daemon is started separately:               |  Discord
            +----------------------------------------------------------------+  voice
```

Why this split solves the requirement:

- The title only connects to the daemon; the **daemon listens** for that
  connection.
- A payload started through an ELF loader is its own process. Closing the app
  or launching a game does not stop it; the voice connection stays up.
- Start the daemon separately through the payload manager or the ELF loader on
  port 9021; the app only connects to it.

## Status

| Part | State |
| --- | --- |
| IPC protocol (`crates/yapvoice-proto`) | Done, host-tested |
| Daemon lifecycle, auth, call state, mute/deafen, reconnect (`crates/yapvoice-daemon`) | Done, host-tested with mock backend |
| PS5 ELF build (Rust `std` + tokio, ps5-payload-sdk) | Wired in CI, not yet run on hardware |
| Native title, controller UI, daemon IPC (`app/`) | Redesigned (own anti-aliased renderer, Inter font, Twemoji); host-rendered in CI, not yet run on hardware |
| On-screen keyboard (QWERTZ, umlauts, symbols) for messages, edits, replies, token and voice IDs | Written, host-rendered |
| Call keeps running when the app closes | Host-tested against the real daemon (`call_survives_app_disconnect`) |
| Games shelf metadata (`app/sce_sys/param-games.json`) | Used by the CI package (category 0, badge 1) |
| **Real Discord voice backend** | **Not linked yet** (mock only) - see below |
| Discord text client | QR/token login; live gateway session (zlib-stream) with servers and icons, categories, permission-filtered channels, DMs and group DMs with avatars, friends and requests, presences, unread and mention badges, typing, reactions, replies, edit/delete, pins, status, logout, notifications |

**Read this before expecting a working call:** the daemon currently runs a mock
voice backend. Text chat uses Discord's HTTP API after QR login; incoming voice
calls and the real Discord voice engine are not linked. Screen capture and
Discord Go Live are also not implemented.

## Requirement check

| Requested | Implemented here | Verified how |
| --- | --- | --- |
| Install through a payload | `yapvoice-daemon.elf` loaded separately via the payload manager or elfldr on 9021 | ELF built in CI; loader upload script `scripts/deploy-daemon.ps1`; hardware pending |
| App in the Games row | `param-games.json` category 0 / badge 1 | Packaged in CI |
| PS5 UI, controller navigation | `app/src/yap_ui.cpp`: Discord-style layout, D-pad focus, L1/R1 servers, L2/R2 channels, right-stick scrolling, message actions, on-screen keyboard | Host preview in CI, CI `make app` |
| Join a call | `JOIN LAST` and `JOIN BY ID`; daemon `join` command | Host integration test `joins_and_leaves_a_call` |
| Browse and send text messages | QR-linked Discord text API through the daemon | REST-backed server/channel/history/send commands; hardware pending |
| Call moves to the payload and survives closing the app | The daemon is a separate process started by elfldr, not a child of the title; only TCP 17777 links them | Host test `call_survives_app_disconnect` joins, closes the app socket, reconnects and still sees the call |
| Voice audio itself | **Not yet**: `voice/discord.rs` is a stub, `voice/mock.rs` is active | Needs the milestone-2 port |

### Persistence, precisely

Start the daemon separately through the payload manager or elfldr on port 9021.
elfldr launches every payload into a separate process that keeps running in the
background, even while playing a game, and survives the uploader going away.
The daemon is therefore not a child of the title: closing the app, or the system
launching a game, removes the app process but not the daemon. The app only
connects to the daemon over `127.0.0.1:17777`; it can also open without a daemon
and displays its offline state. The daemon ignores the app disconnecting
(`keep_call_without_app` defaults to `1`). The integration test reproduces this
sequence against the real daemon.


## Build

Everything is built by one workflow:
[`.github/workflows/yapfast-ps5.yml`](.github/workflows/yapfast-ps5.yml).

It runs, in order:

1. `cargo +stable test --workspace` (host).
2. Installs the PS5 Payload SDK v0.45.
3. `cargo +nightly build -Z build-std` for `targets/x86_64-sie-ps5-std.json`
   -> `yapvoice-daemon.elf`.
4. Clones the native-app boilerplate, overlays `app/src`, patches its video loop
   for continuous controller polling, and builds the validated title folder and
   (best effort) the `.ffpkg`.
5. Uploads `out/` as the `yapfast-ps5` artifact; on a `v*` tag it also creates a
   GitHub release.

Trigger it with a push, a tag, or **Actions -> yapfast-ps5 -> Run workflow**.

For Windows PC login checks, set `YAPFAST_UPSTREAM_ROOT` to a current Yapfast
checkout and run `node scripts/test-discord-login.mjs`. It tests token acceptance
and rejection, a two-captcha QR exchange, and a fresh QR after code 20042 against
the upstream fake server.
Run `node scripts/pc-discord-login.mjs` for a real QR login; it opens the QR and
any requested captcha in the PC browser.

Locally, on Linux/WSL:

```bash
export PS5_PAYLOAD_SDK=/opt/ps5-payload-sdk
bash scripts/build-daemon.sh        # -> target/x86_64-sie-ps5-std/release/yapvoice-daemon
bash scripts/prepare-app.sh
cd native-app && make app && make ffpkg
```

The host daemon needs no PS5 SDK:

```bash
cargo run -p yapvoice-daemon            # mock backend, ./yapfast-data
```

## Install on the console (firmware up to 13.60)

1. Download the `yapfast-ps5` artifact: `PPSA19999/` (title folder),
   `PPSA19999.ffpkg` (if built), `yapvoice-daemon.elf`, and the checksums.
2. With **kstuff** and **ShadowMountPlus** active, copy `PPSA19999/` (or the
   `.ffpkg`) to `/data/homebrew/` and let ShadowMountPlus register it.
   The app then appears in the **Games** row.
3. Start `yapvoice-daemon.elf` separately through your payload manager or
   `scripts/deploy-daemon.ps1` (ELF loader on port 9021) if voice features are
   needed.
4. Start the app. It connects to `127.0.0.1:17777` when the daemon is running;
   otherwise it opens with the daemon offline.
5. On the login screen, choose a way in:
   - **QR code**: scan with the Discord mobile app. If Discord asks for a
     captcha, it opens on the phone through a second QR code. Discord often
     invalidates the QR ticket while the captcha is solved (code 20042); the
     daemon then shows a fresh QR, but if that keeps happening, use e-mail.
   - **E-mail and password**: typed on the console's keyboard. A captcha opens
     on the phone and simply repeats the request with the answer, so nothing
     runs out. Accounts with two-factor login then ask for the authenticator
     code or a backup code. The password is never logged or saved. From a new
     location Discord may first e-mail you to approve the login.
   - **Token**: a QR opens a local page for pasting a token; Discord checks it
     before it is saved. A copied token can sign the other session out.

   Every login request carries the device fingerprint and cookies the web
   client uses, which makes captchas rarer. The daemon keeps the linked session
   in `/data/yapfast/discord-token` with owner-only access.

The CI package uses the Games category. The app does not upload or start the
daemon itself. The Media-category metadata remains in
`app/sce_sys/param.json`; select that file in `scripts/prepare-app.sh` if you
need to build a Media variant. The PLD Manager API's `/loadpayload:{...}` route
is for ELF payloads such as `yapvoice-daemon.elf`, not the app folder or FFPKG;
ShadowMountPlus registers and launches the native app.

## Using the app

The layout follows Discord's desktop client: server rail (with the Home button
for DMs and friends), channel or DM list, the conversation, and an "Active Now"
or profile panel on the right. The footer always shows what the buttons do.

| Button | Action |
| --- | --- |
| D-pad | Move between rail, list and messages; up/down selects |
| Cross | Open / select; on a message: reactions, reply, mention, edit, delete, pins |
| Circle | Back / close |
| Options | Write a message in the open channel |
| L1 / R1 | Previous / next server (Home first) |
| L2 / R2 | Previous / next channel or DM |
| Triangle | In a DM: start a call. In a call: back to the call screen; Triangle there leaves. Elsewhere: voice panel (last channel, join by ID) |
| Square | Mute / unmute while in a call |
| Right stick | Scroll the conversation; scrolling up loads older messages |
| R3 | Show / hide the right panel |
| Touchpad | Settings: status, panel, logout |

- Without a saved Discord login, the app opens on the login screen: QR code,
  e-mail and password, token page, or a preview with sample data.
- Cross on a voice channel joins it, and Triangle in a DM calls it; both open
  the full-screen call: a tile per person with a ring while they talk, a LIVE
  badge on anyone streaming, and buttons for mute, deafen, screen share and
  leave. Circle goes back to the chats while the call goes on (it shows in the
  channel list); Triangle opens the call again, and Triangle in it leaves.
- Until the real voice engine is linked (see below), calls are a preview: the
  call screen says so, nobody hears you, and nobody sees you join or gets a
  call. Watching streams and sharing the PS5's screen need that engine too.
- With the gateway connected, messages, edits, reactions, typing, presences and
  voice members arrive live ("Live" chip in the header); otherwise the app falls
  back to polling. DMs and mentions show as an in-app toast while the app is
  open and as a PS5 notification while you play. Do Not Disturb silences both.
- Notifications follow your Discord notification settings like the phone app:
  per server, category and channel (All messages / Only @mentions / Nothing),
  mutes, suppressed @everyone and role mentions. Message requests and blocked
  users never notify.
- Loading a newer `yapvoice-daemon.elf` while one runs replaces it (from this
  version on). The very first update from an older daemon needs a console
  restart, as the old one cannot be asked to quit.
- Timestamps use the console's time zone and 12/24-hour setting.
- The daemon remembers the last guild/channel (`/data/yapfast/config.txt`).
  Pick the channel once in Discord, then JOIN LAST works from then on.
- Calls persist when the app closes; the daemon keeps the voice connection.
  Set `keep_call_without_app=0` in `config.txt` to leave when the last app
  disconnects.

## Milestone 2: move the Discord voice engine into the daemon

Yapfast's Discord voice path is already its own Rust implementation, not
libwebrtc; that is why this port is realistic. Files to move from
`crates/yapfast-discord/src/` (upstream) into
`crates/yapvoice-daemon/src/voice/discord/`:

| Upstream | Role | Port change |
| --- | --- | --- |
| `call_connection.rs` | Voice gateway, UDP, ICE-like transport, SRTP | Keep as-is; replace clock/thread primitives only if the PS5 needs it |
| `dave.rs` | DAVE E2EE (uses `davey`) | None, pure Rust |
| `rtp.rs`, `rtp/audio.rs` | RTP framing for Opus | None |
| `opus.rs` | Encode/decode | Replace `webrtc-sys` libopus with libopus built by `prospero-clang` |
| `voice_connection.rs` | Voice server identity/handshake | Needs a minimal main-gateway client (below) |
| `voice_regions.rs`, `voice_qos.rs` | Region/QoS helpers | None |

The daemon also needs a **voice-only Discord gateway session**:

1. Read the account token from yapfast's session store (the PS5 build should
   keep it at `/data/yapfast/discord-token`, never in the app).
2. Open the gateway, identify, and keep the session alive.
3. On JOIN, send `VoiceStateUpdate`; wait for `VoiceServerUpdate` + session id.
4. Hand both to `call_connection.rs`; the daemon now owns the call and can
   drop the gateway socket (or keep it for presence).

Audio on the console: `libSceAudioOut` is proven for playback and
`libSceAudioIn` is proven for DualSense microphone capture. Both need a small
C shim exposed to Rust, mirroring `crates/yapfast-core/native/audio_*.c`.
The open risk is mixing the voice stream with a running game's audio; test
that first on hardware with a tone before porting the full pipeline.

`webrtc-sys` is currently only used for libopus in the Discord path. On PS5 it
must not be linked at all.

## Previewing the UI on a PC

The UI renders into a plain framebuffer, so it can be checked without a
console. This writes BMP screenshots of every screen into `preview/`:

```sh
g++ -std=c++20 -O2 -Iapp/src app/src/yap_gfx.cpp app/src/yap_ui.cpp     app/preview/preview_client.cpp app/preview/preview_main.cpp -o yap-preview
./yap-preview preview
```

`scripts/gen-font.py` and `scripts/gen-emoji.py` regenerate the font and
emoji tables; their output is committed, so builds do not need them.

## Notes and limits

- Use a unique `titleId`/`contentId` before distributing; `PPSA19999` is the
  boilerplate's development identity.
- The icon and backgrounds are the boilerplate defaults until replaced in
  `native-app/sce_sys/`.
- App and daemon must match: protocol 2. An older daemon is reported in the
  app as "update the daemon".
- Fonts: [Inter](https://rsms.me/inter/) by Rasmus Andersson, SIL Open Font
  License 1.1 (`app/fonts/Inter-OFL.txt`). Emoji:
  [Twemoji](https://github.com/jdecked/twemoji), (c) Twitter, Inc and other
  contributors, CC-BY 4.0.
- Third-party Discord clients are against Discord's ToS. The upstream README
  covers that risk; it applies here too.
- The CI package uses the Games category (0). Firmware/kstuff combinations
  differ; the Media-category metadata remains available in `app/sce_sys/param.json`.
