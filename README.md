# Overtop

A Rust terminal dashboard for resource use, privacy-sensitive device activity and network connections. One timeline ties observed access to the responsible process and its resource use where the OS exposes that information. **A device handle isn't proof of recording. Uploads during a capture session don't tell us what was sent.**

## Start here

Use your normal desktop account. No root, installer, account, network service or third-party Rust crates. Requires a recent stable Rust toolchain (tested on Rust 1.98), a C linker and the system SQLite 3 and zlib libraries, including their link-time files. For example, Arch has `sqlite` and `zlib`; Debian-based systems use `libsqlite3-dev` and `zlib1g-dev`. macOS development tools provide system libraries and frameworks.

```sh
cargo build --release --offline
./target/release/overtop doctor   # see what this session can observe
./target/release/overtop          # interactive dashboard
```

On Linux, **install `pw-dump` (PipeWire) and `jq` 1.6+ for stream monitoring**. Without them direct device handles may still appear, but stream coverage will be unavailable. Optional integrations: `wayland-info` and `wl-paste` for clipboard format changes on supported wlroots sessions, `journalctl` for opted-in journal metadata, `notify-send` for opted-in desktop notices. The dashboard uses its own Unicode terminal renderer. It needs at least 80 × 24, and 110 × 30 or larger shows the side panel, with a UTF-8 locale; no special font is required.

### Choose how long to monitor

- **Session only** (default): open the dashboard directly. It samples while open, keeps a rolling window in memory and reads any earlier saved history. Closing it ends this observation session. A standalone query takes a short nonpersistent sample.
- **History on**: in another terminal run `./target/release/overtop daemon`. The dashboard and CLI attach automatically through a private, read-only local socket. Close the dashboard without stopping collection. Ctrl-C in the daemon's terminal stops it. Only one recorder can hold the database lock.
- **Start at login**: see [service setup and removal](docs/service.md) for systemd user services and macOS LaunchAgents. `overtop service` prints a definition for the current executable; it never installs anything. If desired, install the binary first with `cargo install --offline --path .`. Check `doctor` again **after** activating a service: a login service may have different desktop access and PATH than your shell.

History starts when the recorder starts. It cannot reconstruct activity while stopped, asleep or logged out. Sampling defaults to **two seconds**. Short-lived processes, streams and sockets can fall between samples. Loss of visibility is not treated as a confirmed stop. Service restarts and significant clock gaps are logged. The dashboard shows local time; saved data and the CLI use UTC.

## Navigate

| Key | View |
| --- | --- |
| `1` | Overview: apps above, connections below, with devices in use, system load, traffic and recent activity beside them. `s` moves between the two tables |
| `2` | Processes: all of them, as a tree, or by disk and network use. The sidebar describes the one under the cursor |
| `3` | Network: connections with their state, age and rates, traffic and listening ports. Sections: listeners, interfaces, packets, hosts, diagnostics |
| `4` | System: CPU cores, load, temperatures and every source Overtop reads from |
| `5` | Privacy: device use over the last ten minutes, what each sense can see, and who used it |
| `6` | Graphs: CPU, memory, GPU and traffic over time, and the busiest apps |
| `a` | All that happened, by category, including process lifetimes and monitoring gaps. Findings carry evidence and severity; `d` dismisses one for this UI session only |
| `,` | Settings, storage and coverage. `Enter` toggles or edits a value, `Esc` goes back |

- `H` / `L`, `Tab` / `Shift-Tab` or `gt` / `gT` change tabs, and `s` moves to the next section of a tab. `j` / `k`, arrows and the mouse wheel move by row, `Ctrl-D` / `Ctrl-U` by half a page, `Ctrl-F` / `Ctrl-B` by a page, `gg` / `G` to the ends; `zt`, `zz` and `zb` place the current row. `?` lists all keys and `q` quits the UI.
- `l` or `Enter` opens what the cursor is on and `h` closes it. In Overview the details take the place of the other table. `i` inspects an app, process, connection or device in full, in a panel that follows the cursor; `J` / `K` scroll it. `c` shows monitoring coverage.
- `/` filters the **current window** of results while you type; `Esc` clears it. Press a lit letter of a heading, exactly as written, or click the heading to sort; repeat to reverse. Every table of Overview, Processes and Network sorts this way, and the sidebar stays beside all of them. For a column-only text filter in Processes and the further sections of Network, press `f` first, then the letter or heading. For example, `f` `I` filters PID. The process tree sorts siblings and keeps every process below its parent.
- A process inspector shows recent CPU/GPU/RAM graphs, parent, executable, device use and network activity; it queries bounded live file/thread metadata only when requested. App RAM totals may count shared pages more than once.
- `Space` freezes the display, not collection. `t` opens the timeline. Move by observation with `←` / `→` or the wheel, click the time bar, jump about 10% with Page Up/Down, or use Home/End. `Enter` inspects that sample, `Esc` cancels, `Space` returns to live. On an event the cursor starts at the latest available sample at or before it, or warns if it predates the oldest sample. The timeline range stays fixed until reopened. `:` accepts a duration ago (`5m`, `2h`, `1d`) or Unix seconds. After entering history, `←` / `→` step between actual samples.
- The timeline uses elapsed time; graphs show successive samples, which may be unevenly spaced. Live graphs scroll continuously, up to one sample behind, so that they never have to guess. Horizontal utilization meters always use 0–100%. Only graphics ease between readings; the numbers show the current sample. The UI holds up to 90 recent frames and a bounded event list; use [CLI queries](docs/cli.md) for earlier or more precise searches.
- `!` on a single live process opens manual actions. Type `pause`, `resume`, `terminate`, `kill`, `nice+`, `nice-` or Linux `affinity:0,2-4`, then retype the PID. Terminating a process can lose work. Process identity and ownership are rechecked; stale, historical, grouped and protected targets are rejected. Linux scheduling changes affect the main thread. Successful actions are logged when history is on. No automatic killing, permission revocation, network blocking or privileged helper.

### Colors

Colors come from the terminal and follow it while the dashboard runs. Terminals that report their palette are asked directly; otherwise the theme file of Renux or Ghostty is read. To choose your own, put a `theme.json` next to `config.conf`. Every entry is optional and changes apply within a second:

```json
{
  "accent": "#bc8cff",
  "background": "#0d1117",
  "text": "#c9d1d9",
  "muted": "#8b949e",
  "faint": "#30363d",
  "selection": "#3b5070",
  "ok": "#3fb950",
  "warning": "#d29922",
  "danger": "#f85149",
  "download": "#4bafa7",
  "upload": "#3fb950",
  "memory": "#58a6ff"
}
```

`NO_COLOR=1` disables colors. `OVERTOP_ANSI=1` keeps to the sixteen terminal colors without blended shades.

## Interpreting observations

`—` means unobserved, not zero. `open` is a device handle or a running device without a confirmed reader. `streaming` is an observed active input route, which may be muted or virtual. A reported label isn't a verified PID. Permission is shown separately, usually `unknown`; Overtop does not infer grants from usage or read private permission databases. **None seen · partial** means nothing was observed through the available sources, not a guarantee that the resource is idle.

On Linux, `Input ×10` can be one compositor such as Hyprland holding ten different input-device paths open. Press `i` on **Privacy → Input** to see the paths and individual observation times. **History → Privacy** retains the separate events.

| Area | Linux | macOS backend (not yet tested on hardware) |
| --- | --- | --- |
| Process and hardware | `/proc`, sysfs, root disk capacity and whole-device rates. Process CPU uses one core = 100%. GPU depends on DRM/driver counters; shared clients and VRAM may be unavailable. | Mach, sysctl, libproc, `ps`, `df`; no GPU, sensor or whole-disk throughput reporting. |
| Audio and video | Active PipeWire graph links to recognizable microphone, desktop-audio, camera and screen sources; visible ALSA capture, V4L2 and input handles. | Core Audio input process status on supported versions; CoreMediaIO running video device where visible, not camera reader attribution. |
| Coverage limits | No universal screenshot, direct compositor, X11 recording or clipboard-read audit. Wayland clipboard **format changes** only when supported; identical-format changes may be missed. | No general screen, screenshot, system-audio capture, direct input or clipboard monitor. |
| Network | Local TCP/UDP socket tables, visible owners and TCP byte rates where available. Totals include interface traffic not attributable to a process. | Built-in `netstat`; interface and socket visibility and attribution vary. |
| System | USB connections, XDG autostart/user unit file changes, suspend hints; opt-in journal warnings and errors, with metadata only. | Launch plist changes and optional diagnostic report counts, not a full unified-log reader. |

On both platforms, `watch_path` opts into metadata changes on exact files/directories, not recursive content inspection. Access timestamps may be delayed or disabled and don't identify the reader. No clipboard contents, keystrokes, application arguments, microphone audio, camera images or screen frames are collected.

### Network and detections

The network pages use OS counters, **not a raw packet sniffer**. `Settings → Detailed packet counters` adds protocol counters and, on Linux where available, packet rates, average bytes/packet, TCP round-trip and segment-size summaries, and retransmits. These are not individual packet records. No payloads, reverse DNS queries, external lookups or remote telemetry. TCP rates need established sockets visible in consecutive samples. Shared sockets, UDP and short-lived connections may have no process rates. Totals count physical cards only, because VPN and bridge traffic also crosses one. Without a physical card they sum every interface except loopback.

Findings include first-observed app/resource pairs in recent history, observed same-process access/upload overlap, CPU and upload thresholds, CPU/upload spikes relative to recent samples, and optional IP list matches. Statistical comparisons start after ten usable samples and reset on monitoring gaps. They are not a malware verdict. The optional `threat_list` is a **local** file up to 1 MiB with one literal IPv4/IPv6 address per line and `#` comments. No automatic list downloads. Desktop notices are generic, off by default and rate limited.

## Data and retention

The history database is private to the account (directory `0700`, database `0600`), **not encrypted by the app**. Paths, application names, device use and endpoints can be sensitive. Don't sync the directory or send complete JSON exports to untrusted agents. Use `OVERTOP_HOME` for an alternative private directory. [Settings and paths](docs/service.md) includes all keys. The settings UI rewrites the config in canonical form; comments and custom formatting are not retained.

Individual events are stored separately from compressed snapshots. The daemon stores snapshots approximately every ten seconds or on privacy, detection and monitoring events. It keeps one per minute after a day, one per 15 minutes after a week, then prunes by age (90 days by default) and size (5 GiB target, adjustable). Older samples are selected, not peak-preserving summaries. The SQLite working files can temporarily exceed the target. Short spikes may not appear in saved graphs.

To clear data, stop the daemon, open Settings with `,` and go to Storage with `s`, select the category and follow the typed confirmation. The UI exits after successful deletion. Clearing an event category **does not** erase related data in snapshots or other events. Select `all` for all saved history. This is not forensic secure deletion.

## Checks

```sh
cargo fmt --check
cargo clippy --offline --all-targets -- -D warnings
cargo test --offline
cargo test --offline -- --ignored  # optional live Linux process and socket checks
```

Tests include synthetic PipeWire routes, timeout and malformed-input cases, process identity, alert filtering, SQLite concurrency and expiry, navigation, and a temporary daemon/client session. They do not need a real recording or send real notifications. Platform parity and long-running performance require testing on the target device.
