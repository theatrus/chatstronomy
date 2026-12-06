# Chatstronomy

Chatstronomy bridges N.I.N.A. with Discord and Matrix, including bot slash
commands for observatory control. The N.I.N.A. plugin reads the running profile
directly and either starts a private local chat runtime or connects outbound to
the hosted Hub.

## Choose a mode

| Mode | N.I.N.A. data path | Chat credentials |
|---|---|---|
| Hosted Hub | Plugin → encrypted WebSocket → [hub.chatstronomy.com](https://hub.chatstronomy.com) | Discord credentials managed by the Hub; pairing credential in Windows Credential Manager |
| Local webhook | Plugin → current-user named pipe → bundled runtime | Discord webhook in Windows Credential Manager |
| Local bot | Plugin → current-user named pipe → bundled runtime | Bot token in Windows Credential Manager; channel in the N.I.N.A. profile |
| Local Matrix | Plugin → current-user named pipe → bundled runtime | Matrix password in Windows Credential Manager; HTTPS homeserver, username, and room in the profile |

Every N.I.N.A. instance runs the plugin. Multiple instances, including ones on
different systems, can connect to one Hub account and be routed independently.
Local mode is intentionally machine-local; use Hub mode when several systems
must share a centralized Discord application.

## Install the N.I.N.A. plugin

Install **Chatstronomy** from N.I.N.A.'s plugin manager. Use the official plugin
repository when the release is available, or add the
[Chatstronomy development repository](https://github.com/theatrus/chatstronomy-nina-plugin)
to N.I.N.A.'s repository list for development builds. Restart N.I.N.A. after
installation, open **Options → Plugins → Chatstronomy**, and choose Hosted Hub or
a local delivery method. Before pairing or starting a local runtime, review the
profile's **Security and privacy** and **Event delivery** selections.

The plugin captures native equipment, image, autofocus, guider, durable
safety-monitor, sequence, cooling and warming, wait, slew, center, plate-solve,
and Target Scheduler state. It reports image-save and sequence-item failures,
and distinguishes clean, failed, stopped, cancelled, and otherwise ended
sequence outcomes instead of assuming every finish event means success.
Autofocus graph input comes from the report matching the completed run. Native
N.I.N.A. Star HFR and Contrast Detection modes and every built-in fit mode are
supported. Hocus Focus reports add available fit quality, accepted-star range,
region, validation, and algorithm details; missing Hocus fields fall back to the
standard N.I.N.A. presentation.

LIGHT-frame posts include available focuser temperature/position and weather
temperature, dew point, and wind. In the plugin, optionally enable an HFR and
star-count chart every N LIGHT frames or a nightly chart at sequence end.
[Chart behavior and compatibility](docs/NINA_PLUGIN_ARCHITECTURE.md#nightly-image-quality-charts).

Supported built-in waits include time, altitude, Moon-altitude, Sun-altitude,
horizon, and safety waits; supported long-running Sequencer+ waits include
condition and manual waits. Private condition expressions and pause reasons
remain inside N.I.N.A.

Timed sequence waits and Target Scheduler waits show their scheduled endpoint
and remaining time. Discord displays times in each viewer's timezone with a
live relative countdown; Matrix displays UTC times and the remaining duration
when the message was sent. A scheduled time being reached does not by itself
mean that the wait or sequence has completed.

Slew and rotator movement diagnostics have independent per-profile event
switches and start off. N.I.N.A. exposes completion callbacks but no public
movement-start callbacks, so the plugin watches equipment motion state. When
both edges are observed, it reports the moving and idle positions, a motion
correlation ID, and the interval between those observations. An ordinary end
means N.I.N.A. first reported the device idle; it does not claim that a
configured settling interval or the operation that requested the move later
succeeded. Mount diagnostics include a requested target when N.I.N.A. provides
one and observed RA/Dec. State-observed starts and ends also include altitude
and azimuth only when **Share observatory location** is enabled; otherwise they
are removed before either local or Hub transmission. N.I.N.A. does not expose a
requested rotator target
at its public start-state boundary. State-observed rotator starts report
available sky and mechanical angles; a recovered start carries the callback's
available logical or mechanical `From` angle. If a short move completes between live state observations,
the plugin recovers a paired start and end from N.I.N.A.'s completion callback,
labels it **Recovered after motion began**, and omits an interval it could not
observe. The callback has no start timestamp, so a recovered mount start
contains callback RA/Dec but no historical altitude or azimuth; its end uses
the available live idle snapshot and is timestamped by the completion callback.
Neither recovery record implies success.

Dome/shutter actions and flat-panel cover, light, and brightness changes use a
dedicated local **Observatory and flat panel** event switch. Connect/disconnect
state for dome, flat-panel, weather, and switch devices uses **Equipment
connections**. Structured observing conditions use two independent controls,
**Weather changes** and **High-wind alerts**, and both start off. Weather-change
posts contain only available, unit-labelled readings such as temperature, dew
point, humidity, pressure, cloud cover, rain rate, wind, sky conditions, and
seeing. They are limited to meaningful changes and at most one routine post per
five minutes; rain starting is delivered immediately. High-wind alerts compare
the greater available wind speed or gust with the locally configured
threshold and send both alert and recovered transitions with hysteresis.
High-wind records contain only wind speed, gust, threshold, and alert state;
an active alert can be resent after reconnecting or changing the threshold to
synchronize status without another chat alert. Missing readings do not clear an
active alert. These events contain no weather-device identity or observatory
location. Weather chat is informational and may be delayed, missing, or
inaccurate; it does not replace N.I.N.A.'s safety monitor or hardware
interlocks. Switch
values and LiveStack data are not captured. Enabled popup notifications and
opt-in raw N.I.N.A. logs remain unstructured text and may contain operational
details.

Per-profile event controls are a hard transmission and privacy boundary:
disabled event families never reach the hosted Hub or local runtime, including
previously buffered events. There is no exception for state reconstruction.
Once N.I.N.A. accepts a locally permitted command, however, its terminal
failure is always delivered as part of that command exchange and is not hidden
by optional event switches. Disabling image delivery also
blocks existing image history and thumbnails; images captured while sharing is
off cannot be retrieved later.
Equipment and status snapshots remain available, but disabled events can leave
historical or intermediate state incomplete. Most event families, including
images and N.I.N.A. popup notifications, start enabled. Raw N.I.N.A. log levels
start disabled and must be enabled individually because logs can contain local
equipment, paths, or other private details. N.I.N.A. logs are not read while
every log level is off.

Chat delivery automatically drops diagnostic floods per telescope. Repeated
errors, logs, and popup notifications are shown at most once per minute for the
same event and details. Errors and warnings allow an initial burst of five,
then one additional message every 12 seconds; other logs and popups allow ten,
then one every six seconds. Excess records are discarded, not queued for later.
Safety transitions, equipment recovery, sequence lifecycle, autofocus results,
and outcomes of accepted remote commands remain outside these limits. The same
protection applies to hosted Hub and local Discord/Matrix delivery.

Chat reports how many messages were elided, at most once per minute. Counts
include both Hub-side drops and plugin-side drops when the connected plugin
supports elision counters. A final notice still appears after a flood stops;
repeated history polls do not replay counts. Elision notices contain counts,
not discarded message text, and respect the original event-sharing controls.

Telescope control is **disabled by default in N.I.N.A.** for every delivery
mode. To allow hardware commands, the telescope owner must enable the plugin's
local master switch and separately approve each individual operation; sequence
validation bypass requires an additional explicit permission. Discord server
permissions can narrow that access but can never enable an operation that the
N.I.N.A. profile has not approved. Asynchronous operations are reported as
accepted, not completed; if an accepted operation later fails, that terminal
failure is always returned to chat as part of the command exchange.
In local Discord-bot mode, only managers of the invoking Discord server can
request approved operations unless an explicit user allowlist is configured;
requests must come from the telescope's configured channel, and direct messages
never gain control authority.

The Hub and local Discord bot expose the same `/chatstronomy` slash commands.
The sequence guards and trigger queues below require plugin **0.1.0.28 or newer**;
updating the Hub alone does not change an older plugin's hardware behavior.
Autofocus, filter changes, and current-target slew/center/rotate requests run
when N.I.N.A. is idle and the camera is available. During an advanced sequence
they queue for the matching **Chatstronomy** trigger before the next eligible
light exposure. Add each required trigger to the target's enclosing instruction
set (or an ancestor containing its exposures). A sequence without the matching
trigger, including the simple sequencer, cannot queue that operation. Requests
expire and are cleared when their sequence, profile, or permissions change.

`/chatstronomy slew-target`, `center-target`, and `center-rotate-target` use
the target and, for rotation, position angle resolved inside N.I.N.A.; chat
cannot supply coordinates. Each needs its own local command permission.
`/chatstronomy autofocus cancel:true` cancels only Chatstronomy's queued or
running autofocus request. `start-sequence` starts the loaded sequence only
while idle; `stop-sequence` asks N.I.N.A. to stop the active sequence.
Cooling and warming remain available during a sequence when locally permitted.
Other hardware commands are rejected while sequencing, including
`abort-capture`; use `stop-sequence` for a coordinated stop. The plugin checks
live sequence state and camera ownership when applying commands, independently
of the Hub and local bot. Chat keeps queued and accepted requests marked as
pending and preserves N.I.N.A.'s rejection reason. See the
[command and trigger guide](docs/HOSTED_SERVICE.md#autofocus-and-sequence-commands)
for setup. Matrix and Discord webhooks provide notifications, not slash commands.

The plugin does not share the observatory's geographic location, derived local
sky coordinates, or stable equipment identifiers by default. An owner can
explicitly opt in to sharing the observatory location for that N.I.N.A. profile;
equipment identifiers remain private. Enabled images, notifications, target
names, or log lines can still contain identifying details; review those choices
before sharing. Enabled sequence sharing can also include user-authored
annotation and message text. Failure summaries can contain sanitized N.I.N.A.
operational error text; local path-shaped strings are redacted before
transmission. Review the hosted service's
[privacy statement](https://chatstronomy.com/hub-privacy.html) and
[terms of service](https://chatstronomy.com/hub-terms.html) before pairing.

## Run the Hub

The production path is [hub.chatstronomy.com](https://hub.chatstronomy.com).
Self-hosters can run the same service:

```bash
chatstronomy hub --hub-config hub.json --init
chatstronomy hub --hub-config hub.json
```

Edit `hub.json` after initialization to configure the public URL, Discord OAuth
application, bot token, signing key, bind address, and SQLite database. See
[docs/HOSTED_SERVICE.md](docs/HOSTED_SERVICE.md).

AutoPierCam can share pier-camera images, opt-in target/action observations, and
newly finalized daily MP4 timelapses through the Hub. Timelapses have a separate
local permission and a Hub-advertised limit (128 MiB by default, configurable up
to 512 MiB with `max_timelapse_bytes`). Clips are temporarily spooled to disk and
streamed to Discord, which may reject files above a destination's own limit.
Older image-only cameras remain compatible.
See the [device protocol](docs/DEVICE_PROTOCOL.md).

An optional [v4 overlay state feed](docs/OBSERVATION_STATE_PROTOCOL.md) supplies
target visits, permitted focuser/external temperatures, and source-owned
saved-LIGHT-frame counts without triggering image posts on reconnect.

## Build and test

Linux builds need `pkg-config` and OpenSSL development headers (`libssl-dev`
on Debian/Ubuntu). Linux executables also need the OpenSSL 3 runtime and
`ca-certificates`. The Discord gateway and HTTP clients use platform TLS
(Schannel on Windows, OpenSSL on Linux) instead of Serenity's obsolete Rustls
dependency. The separate Direct WebSocket client uses current Rustls. Certificate
and hostname verification stay enabled for both TLS backends.

```bash
cargo build --release
cargo test --all-features
cargo clippy --all-targets --all-features -- -D warnings
```

On Windows the release artifact also contains the plugin-owned local runtime.
The plugin repository downloads that signed artifact, verifies its checksum and
signature metadata, and packages it with the N.I.N.A. plugin.

Release archives include the Apache-2.0 application license and the SIL Open
Font License notice for the embedded Liberation Sans chart font. Standalone
executables also expose both notices with `chatstronomy licenses`.

## Architecture

- `src/direct/` — versioned named-pipe and WebSocket protocol
- `src/hub/` — Hub server, authentication, routing, storage, and connected rigs
- `src/chat/` — Discord and Matrix delivery plus slash-command routing
- `src/chat_updater.rs` — state reconciliation and chat notifications
- `src/plugin_runtime.rs` — secure local runtime bootstrap from the plugin
- `contracts/direct/` — published Direct protocol fixtures
- `tests/fixtures/nina/` — sample N.I.N.A. payloads used by runtime tests
- `examples/` — runnable Rust examples

The Direct transport is outbound-only from N.I.N.A. and exposes semantic read
queries and typed commands. It does not open an observatory HTTP listener.

## License

Apache-2.0. Author: Yann Ramin.
