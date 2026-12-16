# Running Overtop as your user

`overtop daemon` runs in the foreground. Try it there first and stop it with Ctrl-C before starting a service. `overtop service` **only prints** a definition for the current executable. It does not install anything, enable login startup, elevate privileges or request permissions. The optional setup below keeps monitoring active after closing the dashboard. Use one daemon per history file, as your normal account.

## Shared settings and history

| Platform | Settings | History |
| --- | --- | --- |
| Linux | `${XDG_CONFIG_HOME:-$HOME/.config}/overtop/config.conf` | `${XDG_STATE_HOME:-$HOME/.local/state}/overtop/history.sqlite3` |
| macOS | `~/Library/Application Support/Overtop/config.conf` | `~/Library/Application Support/Overtop/history.sqlite3` |

Only absolute XDG paths are honored. To put both files in one private directory instead, export `OVERTOP_HOME` with that directory's absolute path before running **both** the client and the service generator. The generator records this override or explicit Linux XDG paths. Regenerate the service if these paths or the executable move. Use a directory owned by you, mode `0700`, not a shared or synced folder. History can reveal app names, endpoints, device activity and watched paths.

Missing settings use defaults. `overtop config` prints the effective settings; don't redirect it over an existing config (the shell would truncate the file before reading). To create a first config without overwriting one:

```sh
# Linux; on macOS use: dir="$HOME/Library/Application Support/Overtop"
dir="${XDG_CONFIG_HOME:-$HOME/.config}/overtop"
dir="${OVERTOP_HOME:-$dir}"
(umask 077; set -C; mkdir -p "$dir" && overtop config > "$dir/config.conf")
```

Edit `config.conf` as UTF-8 (maximum 64 KiB). Use one `key=value` per line. Blank lines and lines starting with `#` are ignored. Whitespace around keys and values is trimmed; no inline comments, quotes, expansion or escapes. Unknown and duplicate keys are errors except for repeatable `watch_path`. Boolean values are `true` or `false`. Run `overtop config` to check your edits and restart the daemon and client to ensure both use them.

| Key | Default | Meaning |
| --- | --- | --- |
| `interval` | `2` | Sampling interval, 1–60 seconds |
| `budget_gib` | `5` | History storage target, 1–1024 GiB; allow extra space for SQLite working files |
| `retention_days` | `90` | History age limit, 1–3650 days; budget may prune earlier |
| `privacy` | `true` | Observe supported resource access metadata |
| `network` | `true` | Observe supported network activity |
| `detailed` | `false` | Opt in to additional network counters where available, not payload logging |
| `system_logs` | `false` | Opt in to supported OS log event metadata |
| `watch_path` | none | Opt in to metadata checks for up to 128 distinct absolute paths, one per line; remove the lines to disable |
| `detections` | `true` | Evaluate local detection rules |
| `cpu_threshold` | `90` | CPU threshold, 1–100 percent |
| `upload_mib` | `10` | Upload threshold, 1–1048576 MiB/s |
| `threat_list` | empty | Optional absolute path to a local IP list; empty disables it |
| `notifications` | `false` | Opt in to desktop alerts; these may appear on a lock screen |
| `color` | `true` | Terminal colors |

For example, `watch_path=/home/alex/My Documents` selects that path, not its entire subtree. Access timestamps can be delayed or disabled; a timestamp change does not identify a reader. Availability depends on the platform, session and permissions. A service can see less than a terminal process. Do not run as root to fill coverage gaps.

## Optional login service

Use the installed binary in its permanent location. Review `overtop service` first. The examples below refuse to overwrite existing definitions. They start collection immediately and on subsequent logins, not while the computer is asleep.

### Linux (systemd user manager)

```sh
units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
mkdir -p "$units" &&
  (umask 077; set -C; overtop service > "$units/overtop.service") &&
  systemctl --user daemon-reload &&
  systemctl --user enable --now overtop.service
systemctl --user status overtop.service
```

Restart after edits with `systemctl --user restart overtop.service`. To stop and remove:

```sh
systemctl --user disable --now overtop.service &&
  rm "${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/overtop.service" &&
  systemctl --user daemon-reload
```

### macOS (LaunchAgent, logged-in desktop session)

```sh
agent="$HOME/Library/LaunchAgents/local.overtop.plist"
mkdir -p "$HOME/Library/LaunchAgents" &&
  (umask 077; set -C; overtop service > "$agent") &&
  plutil -lint "$agent" &&
  launchctl bootstrap "gui/$(id -u)" "$agent"
launchctl print "gui/$(id -u)/local.overtop"
```

Restart after edits with `launchctl kickstart -k "gui/$(id -u)/local.overtop"`. To stop and remove:

```sh
launchctl bootout "gui/$(id -u)/local.overtop" &&
  rm "$HOME/Library/LaunchAgents/local.overtop.plist"
```

Removal leaves history and settings intact. To discard them, first stop every daemon and client, then delete only `history.sqlite3`, its accompanying `-wal`, `-shm` or `-journal` files if present, and `config.conf` from the locations above. Do not delete a whole override directory that might hold unrelated files.
