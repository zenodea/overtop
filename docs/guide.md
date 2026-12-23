# Using Overtop

What a page shows depends on what the system lets an ordinary account see: [coverage, findings and stored data](coverage.md) has the details.

## Choose how long to monitor

- **Session only** (default): open the dashboard directly. It samples while open, keeps a rolling window in memory and reads any earlier saved history. Closing it ends this observation session. A standalone query takes a short nonpersistent sample.
- **History on**: in another terminal run `overtop daemon`. The dashboard and CLI attach automatically through a private, read-only local socket. Close the dashboard without stopping collection. Ctrl-C in the daemon's terminal stops it. Only one recorder can hold the database lock.
- **Start at login**: see [service setup and removal](service.md) for systemd user services and macOS LaunchAgents. `overtop service` prints a definition for the current executable; it never installs anything. If desired, install the binary first with `cargo install --offline --path .`. Check `doctor` again **after** activating a service: a login service may have different desktop access and PATH than your shell.

History starts when the recorder starts. It cannot reconstruct activity while stopped, asleep or logged out. Sampling defaults to **two seconds**. Short-lived processes, streams and sockets can fall between samples. Loss of visibility is not treated as a confirmed stop. Service restarts and significant clock gaps are logged. The dashboard shows local time; saved data and the CLI use UTC.

## Navigate

| Key | View |
| --- | --- |
| `1` | Overview: apps above, connections below, with devices in use, system load, traffic and recent activity beside them. `s` moves between the two tables |
| `2` | Processes: all of them, as a tree, or by disk and network use. The sidebar describes the one under the cursor |
| `3` | Network: connections with their state, age and rates, traffic and listening ports. Sections: listeners, interfaces, packets, hosts, diagnostics |
| `4` | System: CPU cores, load, temperatures, memory, and how full and busy each local drive is |
| `5` | Privacy: device use over the last ten minutes, what each sense can see, and who used it |
| `6` | Graphs: CPU, memory, GPU and traffic over time, and the busiest apps |
| `a` | All that happened, by category, including process lifetimes and monitoring gaps. In Findings, `f` filters by category (performance, privacy, security or monitoring), `Esc` clears the filter, and `d` dismisses one finding for this UI session only |
| `,` | Settings, storage and coverage. `Enter` toggles or edits a value, `Esc` goes back |

- `H` / `L`, `Tab` / `Shift-Tab` or `gt` / `gT` change tabs, and `s` moves to the next section of a tab. `j` / `k`, arrows and the mouse wheel move by row, `Ctrl-D` / `Ctrl-U` by half a page, `Ctrl-F` / `Ctrl-B` by a page, `gg` / `G` to the ends; `zt`, `zz` and `zb` place the current row. `?` lists all keys and `q` quits the UI.
- `l` or `Enter` opens what the cursor is on and `h` closes it. In Overview the details take the place of the other table. `i` inspects an app, process, connection or device in full, in a panel that follows the cursor; `J` / `K` scroll it. `c` shows every source Overtop reads from, how well it can see, and what it sees now.
- `/` filters the **current window** of results while you type; `Esc` clears it. Press a lit letter of a heading, exactly as written, or click the heading to sort; repeat to reverse. Every table of Overview, Processes and Network sorts this way, and the sidebar stays beside all of them. For a column-only text filter in Processes and the further sections of Network, press `f` first, then the letter or heading. For example, `f` `I` filters PID. The process tree sorts siblings and keeps every process below its parent.
- A process inspector shows recent CPU/GPU/RAM graphs, parent, executable, device use and network activity; it queries bounded live file/thread metadata only when requested. App RAM totals may count shared pages more than once.
- `Space` freezes the display, not collection. `t` opens the timeline, a strip below the page with CPU load, traffic, device use and findings over time. `h` / `l` go to the previous and next moment that matters, however long ago, and the whole page moves with them: a device use that started or stopped, a critical finding, or the highest sample of a stretch with the CPU at 80% or more. Its name appears below the cursor. `p` / `n` stop at device use only. `←` / `→` go to the sample before and after, seconds apart, faster while held. `b` / `w` jump by a tenth, `0` / `$` go to the oldest and back to live, `+` / `-` zoom around the cursor. With the mouse, click or drag along the strip, or scroll over it; a click beside a mark lands on it. If no sample was kept from that moment, the page shows the closest one and says how far away it is. `Esc` closes it. `:` accepts a duration ago (`5m`, `2h`, `1d`) or Unix seconds.
- The timeline uses elapsed time; graphs show successive samples, which may be unevenly spaced. Live graphs scroll continuously, up to one sample behind, so that they never have to guess. Horizontal utilization meters always use 0–100%. Only graphics ease between readings; the numbers show the current sample. The UI holds up to 90 recent frames and a bounded event list; use [CLI queries](cli.md) for earlier or more precise searches.
- `!` on a single live process opens manual actions. Pick one with `h` / `l` and `Enter`, or press its lit letter: pause or resume, terminate, kill, slower or faster (its priority; faster usually needs extra rights) and, on Linux, the cores it may use. Terminate and kill ask for `y` first, because they can lose work. Process identity and ownership are rechecked; stale, historical, grouped and protected targets are rejected. Linux scheduling changes affect the main thread. Successful actions are logged when history is on. No automatic killing, permission revocation, network blocking or privileged helper.

## Colors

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
