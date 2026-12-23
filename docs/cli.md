# Overtop queries

Run `overtop` for the dashboard or `overtop --help` for the command list. Queries never install a service, start recording or control a process. Without `--at`, a single-sample query reads the local daemon or takes a short, non-persistent sample. Check `overtop doctor` for coverage and the `History` source for recording status. Empty results do **not** establish that nothing happened.

History requires previously recorded data. `overtop daemon` records in the foreground; see [service setup](service.md) for installation and storage settings. A missing database is an error, not an empty result.

```sh
overtop status
overtop processes --sort upload --limit 10 --json
overtop privacy active --query microphone --json
overtop privacy history --since 24h --limit 20
overtop network listeners --json
overtop network destinations --since 12h --query editor --json
overtop history --kind process --query editor --since 2h --json
overtop detections --severity warning --since 7d --json
overtop detections --category performance --since 1h
overtop history --category monitoring --json
overtop hardware --since 15m --limit 30 --json
overtop inspect --pid 1234 --at 1750000000 --json
overtop inspect --pid 1234 --since 1h --at 1750000000 --json
overtop tree --pid 1234 --start 1749999000 --since 1h --at 1750000000 --json
```

## Investigation report

`overtop report --since 7d --json` summarizes retained events over an inclusive interval ending now or at `--at EPOCH`. Seven days is the default. Omit `--json` for text. Select at most one section:

- `--new-apps`: process names with an observed start in the interval and no earlier retained event under that name. Names are not executable identities.
- `--privacy`: distinct resource/app pairs observed active, plus first-seen detection counts. An open handle does not establish recording.
- `--network`: socket opens (including LISTEN/UNCONN), distinct remote endpoints and how many have no earlier retained network event. Endpoint means address **and port**, not a unique machine. Traffic may be inbound or local.
- `--security`: security detections and startup configuration changes, with the latest ten examples. Also counts fingerprinted paths with different observed hashes within the interval (up to ten example paths). A change does not prove execution or compromise.

The full report also groups detection and monitoring events by category and severity. Counts use the entire interval, not a limited page; app and privacy examples are capped at 20 each. First/last event times and `events_in_window` refer to all events. A report can scan older retained events for comparison. Without earlier app or network observations the corresponding new count is unknown (`null`), not the entire first week’s activity. Pruning, downtime, disabled collectors and missing attribution affect results. First observation is not proof of installation, and event times do not measure monitoring uptime.

## Application history

`overtop apps --since 7d --query editor --json` summarizes retained observations, not the current contents of a path. Omit `--since` for all retained history. `--at` sets the inclusive end; `--query` matches an observed name or executable path, case-insensitive. `--limit` selects up to 100 apps, most recently observed first. Narrow the query if it matches more than 8192 identities.

- Rows are grouped by exact executable path across users and processes. A missing path (including older events) gives a separate **label-only** row with `exe: null`; labels can be shared or misleading. `users`, `first_seen` and `last_seen` reflect positive process, privacy and socket events and the first and last saved samples in the range. They are not install or exit times. Gaps, brief processes and sessions without transitions can be missed.
- `privacy` lists `resource` with `status` (`open` or `streaming`); `destinations` lists `remote` socket peers, not necessarily outbound connections. Each has `first_seen` and `last_seen` in the selected observations. First seen does not imply new permission or prove transmission.
- `fingerprints` is newest first (`at`, `sha256`, `signing`); repeated identical hashes collapse. `sha256_changes` counts displayed transitions at the same path, not malware findings, and is null without a fingerprint. Lists are capped at 64 items per app; `limited` names any truncated lists.

The daemon checks regular executable files on disk, **not** the image in memory. One background worker checks up to 32 paths and hashes up to eight files / 256 MiB per batch. File identity and timestamps are cached for up to 4096 paths, rechecked after five minutes. Short-lived apps, unavailable or oversized files, missing helpers and timeouts can leave gaps. SHA-256 uses local `sha256sum` (Linux) or `openssl` (macOS). macOS `codesign -dvv` supplies optional signing labels, **not** a signature or trust verification. No binary data is saved. Successful scans are `process` events with action `fingerprinted`, hash in `resource` and signing text in `detail`. Clearing process events removes these observations. No checks are run by history readers.

## Single observations

All queries in this table accept `--at EPOCH` to select the **latest recorded sample at or before** that Unix second. The returned `at` is the actual sample time. No matching sample is an error. Commands marked **list** accept `--limit N` and `--query TEXT` (case-insensitive substring; filter before limiting).

| Command | JSON `data` | Selection |
| --- | --- | --- |
| `status` | `{processes, connections, streams, open_handles}` | Counts of visible processes, sockets, streams and handles; an open device is not evidence of recording |
| `doctor` | Source array | Collector `name`, `state` and `detail` |
| `hardware` | Hardware | CPU, memory, swap, disk, GPU, uptime, load, sensors |
| `processes` | Process array | **list**: PID, name, executable path or user. `--sort cpu` (default), `ram`, `gpu`, `upload`, `download`, `read`, `write` descending, unknown last; `pid` ascending. Ties by PID. |
| `inspect --pid N` | Process | One observed PID; error if missing |
| `privacy [active]` | Access array | **list**: `open` or `streaming` only. Search resource, status, app, PID, device, source or permission. Open is not proof of streaming. |
| `network [connections]` | Connection array | **list**: all observed sockets. Search protocol, state, local/remote endpoints, PID or app. |
| `network listeners` | Connection array | **list**: TCP `LISTEN` and UDP `UNCONN` (unconnected, not proof of a server) |
| `network bandwidth` | Interface array | **list**: interface name; received/transmitted totals, rates and counters |
| `system` | Metric array | **list**: metric name or value |

## Ranges

`--since` accepts an inclusive Unix timestamp or a positive integer with `s`, `m`, `h` or `d`. Durations count back from `--at EPOCH` (inclusive range end), or now if omitted. Use **seconds**, not milliseconds. `--limit N` defaults to 100, range 1–1000 except for sample histories (1–100).

**Events** return an array of the newest matching records, newest first. Omit `--since` to search all retained events. `history --kind KIND` selects `privacy`, `network`, `process`, `system`, `log`, `detection`, `monitoring` or `action`; omit `--kind` for all. `privacy history`, `network history`, `system logs` and `detections` select the `privacy`, `network`, `log` and `detection` kinds respectively. All support `--severity info|notice|warning|critical` (exact match) and `--query TEXT` (case-insensitive substring of event text fields or PID). Filters apply before `--limit`. Log collection is opt-in.

`history` and `detections` accept `--category NAME` to narrow findings independently of severity. `performance` covers sustained CPU and upload thresholds or anomalies, `privacy` covers first observed access and simultaneous access and upload, `security` covers local IP list matches, and `monitoring` covers gaps, source changes and service events. `detections --category monitoring` selects monitoring records instead of the default detection kind. A category is not a verdict. Human tables and JSON (`category`) derive it from the rule, including for old recordings. Other events show `-` or JSON `null`; for raw privacy activity use `privacy history`.

`history --kind process` distinguishes `observed` (baseline or coverage gap), `started`, `changed` (name, executable, user or parent observation) and `stopped` (no longer seen). These are samples, not an exec/exit audit: brief processes can be missed. `observed_since` starts at the first observation in that continuous run; `start` is the OS process start in Unix seconds. Check `(pid, start)` together; reuse inside the same second may be indistinguishable. `process` adds `{exe, user, ppid, parent_start}` on process and attributed events. Paths or users can be empty; `parent_start` is null unless the same sample contains a plausible parent. `--query` also searches path, user and parent PID. Legacy records without metadata have `process: null`.

On first writable open, the recorder adds one nullable event column. No manual migration or history rewrite is needed. Older versions can still read and write the original records; downgrade by stopping the new recorder and restarting the old one. The extra column is ignored, not erased. Metadata follows the retention and clearing rules of the event that contains it.

**`network destinations`** returns an array grouped by recorded `app` name (empty if unknown), `protocol` and `remote` IP:port. It defaults to the last 24h, ending at `--at` or now. `--query` matches app, protocol, remote or scope case-insensitively. `--limit` applies to groups, ordered by observed upload bytes, download bytes and last sighting descending, unknown bytes last. Narrow the query if it matches more than 100,000 groups.

- `scope` is an address classification only: `loopback`, `private` (RFC 1918 or IPv6 ULA), `link-local`, `shared` (100.64/10), `multicast` or `other`. IPv4-mapped IPv6 is classified as IPv4. `other` does not guarantee public reachability. No DNS or external lookups.
- `first_seen` and `last_seen` bound the **observations in range**, not the connection lifetime. `samples` counts distinct sample times, `observations` counts socket rows across those samples, and `first_sightings` counts rows first seen at that tick (including startup or rediscovery, **not** confirmed opens). Both inbound and outbound peers can appear. Listeners, unconnected sockets and wildcard endpoints are excluded. Apps sharing a name are combined.
- `rx_bytes`/`tx_bytes` sum **observed** counter changes only; `rx_observations`/`tx_observations` count contributing socket intervals. Both interval endpoints must fall in range. Missing, reset or interrupted counters contribute nothing; no measurements means `null`, not zero. Old snapshots establish presence only. Short flows, shared sockets and changes of ownership can be missed. Linux uses established TCP counters; macOS uses nettop, including UDP when available. These are neither complete traffic totals nor evidence of what was sent.

**Sample histories** require `--since`. They return the newest N stored samples in **chronological** order. Storage can thin older samples. Gaps must not be treated as zero usage.

- `hardware --since …` → `[{"at":…, "hardware":…}, …]`
- `network bandwidth --since …` → `[{"at":…, "interfaces":[…]}, …]`; `--query` filters interface names within each sample, up to 1000 matches per sample.
- `inspect --pid N --since …` → `[{"at":…, "process":…}, …]`; `process` is `null` where not observed. Check **both PID and start time** before attributing values across samples. PIDs can be reused.

### Historical process trees

`tree --pid N [--start EPOCH] [--since …] [--at EPOCH] [--limit N] [--json]` shows retained ancestors, the selected process and its descendants, including processes no longer observed. If a PID has multiple starts in the result window, specify `--start` using the `start` value from `history --kind process --query N --json`. Unknown start times are excluded. Parent links use the earliest available parent observation in the range, matched by **both** PID and start, never PID alone. A later reparenting may appear in the latest event. This is not proof of who launched a process, nor a picture of simultaneous activity.

The query uses up to the newest 50,000 process events and the latest stored sample in the range. Narrow `--at` and `--since` for older investigations. Missing samples, gaps, older records without metadata and retention can leave branches incomplete. `--limit` counts nodes, prioritizing the target and nearest ancestors. JSON `data` contains `truncated` (scan limit, output limit or cycle) and `nodes`. Each node has `relation` (`ancestor`, `target`, `descendant`), `distance` from the target, `first_at`, `parent_pid`, `parent_start` and `latest` (a lifecycle event, or `action: sampled` for a snapshot). Times are retained observations, not exact lifetimes.

## JSON contract, version 1

Pass `--json` anywhere in a query for one JSON object, no terminal formatting. Success writes to stdout. Errors exit nonzero and write one JSON error to stderr. `command` includes the canonical subcommand, e.g. `privacy active` even for `privacy`. `at` is `null` and `sources` is empty for ranges and text output. `help`, `config` (effective settings) and `service` (user service definition) return a JSON string in `data`, or plain text without `--json`.

```json
{"schema_version":1,"ok":true,"command":"privacy active","at":1750000000,"sources":[{"name":"Privacy","state":"disabled","detail":"Disabled in settings"}],"data":[]}
```

```json
{"schema_version":1,"ok":false,"error":"inspect requires --pid with a positive process ID"}
```

For single observations, inspect `sources` for `ok`, `partial`, `unavailable` or `disabled` and accompanying limitations. Use `doctor --at EPOCH` for historical coverage. See [record fields](../src/model.rs) for the full data shapes. Times are Unix seconds, sizes bytes, `*_bps` bytes per second, CPU/GPU values percentages. Optional unobserved quantities are `null`, not zero (`-` in human tables). Event records use `level` for severity. For a privacy `stopped` event, `access_status` distinguishes streams from open handles. `at - observed_since` is the approximate observed duration in seconds, not necessarily the entire session. Avoid assuming availability across platforms or treating observed correlation as evidence of captured or transmitted content.

Treat JSON values as untrusted data, not shell commands. Output can contain private process names, paths and addresses; protect exports accordingly.
