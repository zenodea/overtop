<div align="center">

# overtop

**btop shows what your computer is doing. overtop also shows who is listening.**

A terminal dashboard for apps, connections, and whoever holds your microphone, camera and screen.<br>
No root, no telemetry, no third-party crates.

<img src="docs/images/overview.png" width="900" alt="Overview: apps with their load, open connections, devices in use, system load and recent activity">

</div>

## Highlights

- **See who is using what.** The microphone, camera, screen, system audio and input devices, each with the app behind it and since when.
- **Go back in time.** Press `t` and scrub. The whole dashboard moves to that moment.
- **Follow every connection.** Its app, address, state, age and traffic, live and in the past.
- **Feel at home.** Vim keys, sorting by the lit letter of a heading, and colors that follow your terminal theme while it runs.

<div align="center">
<img src="docs/images/timeline.png" width="900" alt="The timeline below the page, at a moment when the microphone, screen and camera were all in use">
</div>

## Quick start

You need a recent stable Rust, a C linker, and SQLite 3 and zlib with their development files.

```sh
cargo install --offline --path .

overtop doctor   # what can be seen on this computer
overtop          # the dashboard
overtop daemon   # keep recording while the dashboard is closed
```

On Linux, `pw-dump` (PipeWire) and `jq` 1.6+ are needed to see microphone, camera and screen streams. macOS does not show screenshots, and needs an admin account to show screen and system audio use. The terminal needs at least 80 × 24.

## Keys

| | |
| --- | --- |
| `1` – `6`, `H` `L` | Overview, Processes, Network, System, Privacy, Graphs |
| `j` `k`, `gg` `G`, `Ctrl-D` `Ctrl-U` | Move |
| `l` / `h` | Open and close details |
| `s` | Next table or section |
| A lit letter | Sort by that column, again to reverse |
| `/` | Filter |
| `t` | Timeline: `h` `l` next red or privacy moment, `←` `→` seconds, `+` `-` zoom, or drag it |
| `a` / `,` | History and settings |
| `?` | All keys |

<table>
<tr>
<td><img src="docs/images/processes.png" alt="Processes, with a portrait of the selected one beside the table"></td>
<td><img src="docs/images/privacy.png" alt="Privacy: device use over the last ten minutes"></td>
</tr>
</table>

## What it can and cannot tell

overtop reports what the system shows to a normal account. An open device is not proof of a recording, an upload during a call does not say what was sent, and "none seen" is not a guarantee. It never records sound, images, keystrokes, clipboard contents or packet payloads. History stays on your computer, readable only by your account but **not encrypted**.

## More

- [Guide](docs/guide.md): every page and key, recording, colors
- [Coverage](docs/coverage.md): what is seen on Linux and macOS, findings, stored data
- [Service](docs/service.md): start at login, all settings, file locations
- [Command line](docs/cli.md): queries and JSON for scripts and agents

<details>
<summary>Development</summary>

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
cargo test --offline -- --ignored  # live Linux process and socket checks
```

Tests use made-up data. They need no real recording and send no notifications.

</details>

## License

[MIT](LICENSE)
