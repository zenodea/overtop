# pw-dump graph: only a running capture client receiving an active link is a reader.
def captures($kind):
    .["media.class"] == ("Stream/Input/" + $kind) or
    (.["media.class"] == null and .["media.category"] == "Capture" and .["media.type"] == $kind);

# Every node whose sound can reach the given ones: over links, and inside an effect or loopback,
# whose parts share a group without being linked.
def upstream($feeds):
    . as $seen | ([.[], ($feeds[.[] | tostring] // [] | .[])] | unique) as $all |
    if $all == $seen then $all else $all | upstream($feeds) end;

def real_microphone:
    .["media.class"] == "Audio/Source" and (.["node.virtual"] | tostring) != "true" and
    .["device.class"] != "monitor";

def resource($src; $dst; $producer; $origins):
    $src["media.class"] as $class |
    if $dst | captures("Audio") then
        if $class == "Audio/Sink" or $class == "Stream/Output/Audio" or
           $src["device.class"] == "monitor" or (($src["node.name"] // "") | endswith(".monitor")) then
            "System audio"
        # Noise removal and effects sit between a microphone and the app that listens.
        elif ($class == "Audio/Source" or $class == "Audio/Source/Virtual") and
             ($dst["stream.capture.sink"] | tostring) != "true" and
             any($src, $origins[]; real_microphone) then
            "Microphone"
        else empty end
    elif ($dst | captures("Video")) and
         ($class == "Video/Source" or $class == "Video/Source/Virtual" or $class == "Stream/Output/Video") then
        if $src["media.role"] == "Screen" then "Screen"
        elif $src["media.role"] == "Camera" or $src["device.api"] == "v4l2" or
             $src["device.api"] == "libcamera" then "Camera"
        # These portals export a Video/Source without a media.role.
        elif $producer == "xdg-desktop-portal-hyprland" or $producer == "xdg-desktop-portal-wlr" then "Screen"
        else empty end
    else empty end;

def running_node: select(.type == "PipeWire:Interface:Node" and .info.state == "running") | .info.props;
def client($graph):
    $graph[(.["client.id"] | tostring)] |
    if .type == "PipeWire:Interface:Client" then .info.props else {} end;

if type != "array" or (any(.[]; .type == "PipeWire:Interface:Node") | not)
then error("Missing PipeWire graph") else . end |
INDEX(.[]; .id) as $graph |
[.[] | select(.type == "PipeWire:Interface:Link" and .info.state == "active") | .info] as $links |
([.[] | select(running_node) | {id, group: .info.props["node.link-group"]}]) as $nodes |
(reduce ($links[] | [."input-node-id", ."output-node-id"]) as [$to, $from] ({}; .[$to | tostring] += [$from]) |
 reduce ($nodes | group_by(.group)[] | select(.[0].group != null) | map(.id)) as $group
   (.; reduce $group[] as $id (.; .[$id | tostring] += $group))) as $feeds |
$links[] as $link |
($graph[($link["output-node-id"] | tostring)] | running_node) as $src |
($graph[($link["input-node-id"] | tostring)] | running_node) as $dst |
($dst | client($graph)) as $owner |
[[$link["output-node-id"]] | upstream($feeds)[] | $graph[tostring] | running_node] as $origins |
resource($src; $dst; ($src | client($graph) | .["application.process.binary"]); $origins) as $resource |
# Don't retain window titles, media names or command lines.
[$resource,
 (if $resource == "Screen" or $src["media.class"] == "Stream/Output/Audio" then null
  else $src["node.description"] // $src["node.name"] end) // "Node #\($link["output-node-id"])",
 # Portal peers can be intermediaries rather than the reader.
 (if $owner["pipewire.access"] == "portal" or $owner["pipewire.access.portal.app_id"] != null
  then null else $owner["pipewire.sec.pid"] end), $owner["application.process.id"],
 ($owner["application.name"] // $dst["application.name"] // $owner["application.process.binary"])] |
map(if type == "string" then .[:128] else . end) | @tsv
