# What Overtop can see

## Interpreting observations

`—` means unobserved, not zero. `open` is a device handle or a running device without a confirmed reader. `streaming` is an observed active input route, which may be muted or virtual. A reported label isn't a verified PID. Permission is shown separately, usually `unknown`; Overtop does not infer grants from usage or read private permission databases. **None seen · partial** means nothing was observed through the available sources, not a guarantee that the resource is idle.

On Linux, `Input ×10` can be one compositor such as Hyprland holding ten different input-device paths open. Press `i` on **Privacy → Input** to see the paths and individual observation times. **History → Privacy** retains the separate events.

| Area | Linux | macOS |
| --- | --- | --- |
| Process and hardware | `/proc`, sysfs, root disk capacity and whole-device rates. Process CPU uses one core = 100%. GPU depends on DRM/driver counters; shared clients and VRAM may be unavailable. | Mach, sysctl, libproc, `ps`, `df`, and `ioreg` for total GPU load and whole-device rates without disk images; processor and graphics temperatures and fans from the hardware controller, checked on an M5 Max only. No GPU use per process. |
| Audio and video | Active PipeWire graph links to recognizable microphone, desktop-audio, camera and screen sources; visible ALSA capture, V4L2 and input handles. | Core Audio input process status on supported versions; CoreMediaIO running video device where visible, not camera reader attribution. |
| Coverage limits | No universal screenshot, direct compositor, X11 recording or clipboard-read audit. Wayland clipboard **format changes** only when supported; identical-format changes may be missed. | Input shows programs that receive every key press through an event tap, not other ways to listen. Clipboard **changes** only, not who copied or read it. Screen and system audio come from the log lines macOS writes for its own menu bar indicators, which needs an admin account. Single screenshots are not seen. |
| Network | Local TCP/UDP socket tables, visible owners and TCP byte rates where available. Totals include interface traffic not attributable to a process. | Built-in `nettop` for sockets, owners and TCP/UDP byte rates, without connections in `TIME_WAIT`; `netstat` for interface totals. |
| System | USB connections, XDG autostart/user unit file changes, suspend hints; opt-in journal warnings and errors, with metadata only. | Launch plist changes and optional diagnostic report counts, not a full unified-log reader. |

On both platforms, `watch_path` opts into metadata changes on exact files/directories, not recursive content inspection. Access timestamps may be delayed or disabled and don't identify the reader. No clipboard contents, keystrokes, application arguments, microphone audio, camera images or screen frames are collected.

## Network and findings

The network pages use OS counters, **not a raw packet sniffer**. `Settings → Detailed packet counters` adds protocol counters and, on Linux where available, packet rates, average bytes/packet, TCP round-trip and segment-size summaries, and retransmits. These are not individual packet records. No payloads, reverse DNS queries, external lookups or remote telemetry. TCP rates need established sockets visible in consecutive samples. Shared sockets, UDP and short-lived connections may have no process rates. Totals count physical cards only, because VPN and bridge traffic also crosses one. Without a physical card they sum every interface except loopback.

Findings include first-observed app/resource pairs in recent history, observed same-process access/upload overlap, CPU and upload thresholds, CPU/upload spikes relative to recent samples, and optional IP list matches. Thresholds and spikes must last ten seconds, so a shorter burst is **not** reported. Comparisons start after ten usable samples and reset on monitoring gaps. They are not a malware verdict. The optional `threat_list` is a **local** file up to 1 MiB with one literal IPv4/IPv6 address per line and `#` comments. No automatic list downloads. Desktop notices are generic, off by default and rate limited.

## Data and retention

The history database is private to the account (directory `0700`, database `0600`), **not encrypted by the app**. Paths, application names, device use and endpoints can be sensitive. Don't sync the directory or send complete JSON exports to untrusted agents. Use `OVERTOP_HOME` for an alternative private directory. [Settings and paths](service.md) includes all keys. The settings UI rewrites the config in canonical form; comments and custom formatting are not retained.

Individual events are stored separately from compressed snapshots. The daemon stores snapshots approximately every ten seconds or on privacy, detection and monitoring events. It keeps one per minute after a day, one per 15 minutes after a week, then prunes by age (90 days by default) and size (5 GiB target, adjustable). The SQLite working files can temporarily exceed the target.

The **timeline** also keeps CPU and total network traffic (download + upload) statistics from each daemon tick, including those between saved snapshots. Windows start at a full snapshot and widen with retention to a minute, then 15 minutes. The strip plots peaks at their observed times. On wide terminals, visiting a historical window shows **min/mean/max** in the timeline heading. Means weight observed ticks equally, excluding unavailable values. A peak can outlive its exact snapshot: the page still shows a real nearby sample, not reconstructed process data. Other graphs and CLI sample histories use snapshots, as do recordings made before this feature. Bursts between ticks cannot be recovered.

Graph summaries live in an additional SQLite table created automatically by the writer. Older versions can still read the original snapshots and events; reverting the binary stops collecting new summaries. Clearing snapshots or all history also removes the summaries.

With network monitoring enabled the daemon also stores compressed peer observations and available byte deltas each tick for [`network destinations`](cli.md#ranges), subject to the same age and size limits. This can shorten retained history on busy hosts. The additional `destination_samples` table is created on writer startup; original records and the live socket format are unchanged. Older binaries ignore the new table (including during cleanup). Before downgrading, stop the daemon and back up the private database; to discard just these additional records, drop `destination_samples` on the stopped database. The new daemon recreates it empty on next startup.

To clear data, stop the daemon, open Settings with `,` and go to Storage with `s`, select the category and follow the typed confirmation. The UI exits after successful deletion. Clearing `network` removes network events and peer counter samples; `snapshots` also removes the peer counter samples. Clearing an event category **does not** erase related data in full snapshots or other events. Retained snapshots can still show peers without byte totals. Select `all` for all saved history. This is not forensic secure deletion.
