#!/bin/sh
# A cluster of imux sessions in containers, each a mesh node, joined over
# the mesh to a session on this machine (outside the containers):
#
#   examples/cluster/cluster.sh up [NODES]   # make keys and configs, start it
#   examples/cluster/cluster.sh test         # channels and commands across it
#   examples/cluster/cluster.sh measure      # memory, CPU, traffic, timings
#   examples/cluster/cluster.sh down         # stop it, the host session too
#
# The host's session is `cluster` (imux attach -t cluster); the nodes are
# node1… (docker compose exec node1 imux …). Each node keeps a channel of
# crew.* open to the host, a QUIC stream of its own: `imux pub crew.x` in
# a node is heard by `imux sub 'crew.*'` here, and back. Keys and configs
# are this cluster's own, in $CLUSTER (target/cluster): nothing of the
# person's mesh is used.
#
# CLAUDE=1 puts Claude Code in the nodes and the repository at /work
# (read-only); TOKEN_FILE names a file holding a `claude setup-token`
# token, handed to the nodes through compose's environment only (never
# written into $CLUSTER or the image). The host session runs imux agents,
# so crew.py --cluster runs agents in the nodes (NAME@NODE=PROMPT).
set -eu
cd "$(dirname "$0")/../.."
ROOT=$PWD
CLUSTER=${CLUSTER:-$ROOT/target/cluster}
# CLUSTER_BIN: a folder holding an imux already built (a recording's copy);
# without it, this checkout's debug build, made first.
BIN=${CLUSTER_BIN:-$ROOT/target/debug}
DOCKER=${DOCKER:-docker}
PORT=47001
NET=172.31.250
SESSION=cluster
compose() { $DOCKER compose -p imux-cluster -f "$CLUSTER/compose.yaml" "$@"; }
mesh() { "$BIN/imux" mesh --config "$CLUSTER/host/mesh.toml" --key "$CLUSTER/host/key" "$@"; }
id_of() { "$BIN/imux" mesh --key "$1/key" id; }

up() {
    nodes=${1:-3}
    [ -n "${CLUSTER_BIN:-}" ] || cargo build -q -p imux
    rm -rf "$CLUSTER" && mkdir -p "$CLUSTER/host/config/imux/extensions"
    if [ -n "${TOKEN_FILE:-}" ]; then
        # Into compose's environment only: never printed, never a file here.
        CLAUDE_CODE_OAUTH_TOKEN=$(tr -d '[:space:]' < "$TOKEN_FILE")
        export CLAUDE_CODE_OAUTH_TOKEN
    fi
    host_id=$(id_of "$CLUSTER/host")
    # The host: each node a peer it reaches at its address, an operator
    # (it runs commands there), allowed to publish crew.* here.
    {
        echo "listen = [\"/ip4/$NET.1/udp/$PORT/quic-v1\"]"
        n=1; while [ "$n" -le "$nodes" ]; do
            mkdir -p "$CLUSTER/node$n/config/imux/extensions"
            echo "[peer.node$n]"
            echo "id = \"$(id_of "$CLUSTER/node$n")\""
            echo "role = \"operator\""
            echo "addr = [\"/ip4/$NET.$((10 + n))/udp/$PORT/quic-v1\"]"
            echo "publish = [\"crew.*\"]"
            echo "tags = [\"cluster\"]"
            n=$((n + 1))
        done
    } > "$CLUSTER/host/mesh.toml"
    printf 'command = ["%s", "mesh", "--config", "%s", "--key", "%s"]\nrole = "admin"\n' \
        "$BIN/imux" "$CLUSTER/host/mesh.toml" "$CLUSTER/host/key" \
        > "$CLUSTER/host/config/imux/extensions/mesh.toml"
    # Agents in the nodes are spawned and watched from here.
    printf 'autostart = true\n' \
        > "$CLUSTER/host/config/imux/extensions/agents.toml"
    # Each node: the host its one peer, an operator there too, a channel
    # of crew.* kept open to it.
    {
        echo "networks:"
        echo "  mesh:"
        echo "    ipam:"
        echo "      config: [{subnet: $NET.0/24, gateway: $NET.1}]"
        echo "services:"
        n=1; while [ "$n" -le "$nodes" ]; do
            dir=$CLUSTER/node$n
            cat > "$dir/mesh.toml" <<TOML
listen = ["/ip4/0.0.0.0/udp/$PORT/quic-v1"]
[peer.host]
id = "$host_id"
role = "operator"
addr = ["/ip4/$NET.1/udp/$PORT/quic-v1"]
publish = ["crew.*"]
channels = ["crew.*"]
TOML
            printf 'command = ["imux", "mesh", "--config", "/cluster/node%s/mesh.toml", "--key", "/cluster/node%s/key"]\nrole = "admin"\n' \
                "$n" "$n" > "$dir/config/imux/extensions/mesh.toml"
            cat <<YAML
  node$n:
    build: {context: $ROOT/examples/cluster, args: {CLAUDE: "${CLAUDE:-0}"}}
    image: imux-cluster-node:$( [ "${CLAUDE:-0}" = 1 ] && echo claude || echo plain )
    hostname: node$n
    user: "$(id -u):$(id -g)"
    init: true
    command: ["imux", "server", "-s", "node$n"]
    environment:
      XDG_CONFIG_HOME: /cluster/node$n/config
      XDG_STATE_HOME: /tmp/state
      CLAUDE_CODE_OAUTH_TOKEN: \${CLAUDE_CODE_OAUTH_TOKEN:-}
    volumes:
      - $BIN:/opt/imux:ro
      - $CLUSTER:/cluster:ro
      - $ROOT:/work:ro
    networks:
      mesh: {ipv4_address: $NET.$((10 + n))}
YAML
            n=$((n + 1))
        done
    } > "$CLUSTER/compose.yaml"
    compose up -d --build --quiet-pull 2>&1 | grep -v '^ *#\|Container\|Network\|Building\|^$' || true
    # The host's session, its mesh listening on the cluster's network.
    XDG_CONFIG_HOME=$CLUSTER/host/config "$BIN/imux" kill -t "$SESSION" >/dev/null 2>&1 || true
    # Its panes run this build's imux (imux pub, imux sub) as the nodes do.
    PATH=$BIN:$PATH XDG_CONFIG_HOME=$CLUSTER/host/config "$BIN/imux" new -s "$SESSION" -d
    printf 'waiting for the nodes'
    tries=0
    while :; do
        joined=$(mesh_peers | grep -o '"connected": *true' | wc -l)
        [ "$joined" -ge "$nodes" ] && break
        tries=$((tries + 1))
        # A minute, and a second more for each node: a hundred start slower.
        [ "$tries" -ge $((60 + nodes)) ] && { echo; echo "only $joined of $nodes nodes joined"; exit 1; }
        printf '.'; sleep 1
    done
    echo " $nodes joined"
    echo "  imux attach -t $SESSION             the host's session"
    echo "  imux sub -t $SESSION 'crew.*'        what the nodes publish"
    echo "  $DOCKER compose -p imux-cluster exec node1 imux pub crew.hi hello"
    echo "  examples/cluster/cluster.sh run node1 uname -a"
}

mesh_peers() {
    "$BIN/imux" call -t "$SESSION" mesh.peers '{}' 2>/dev/null || true
}

nodes() { compose ps --services 2>/dev/null | sort; }

run() {
    node=$1; shift
    mesh run "$node" -- "$@"
}

test_cluster() {
    count=$(nodes | wc -l)
    [ "$count" -gt 0 ] || { echo "no cluster: examples/cluster/cluster.sh up"; exit 1; }
    out=$(mktemp)
    # Out: each node publishes in its own session; the host hears all.
    "$BIN/imux" sub -t "$SESSION" --topic -n "$count" 'crew.*' > "$out" &
    sub=$!
    sleep 1
    for node in $(nodes); do
        compose exec -T "$node" imux pub -t "$node" crew.hello "from $node"
    done
    wait "$sub"
    for node in $(nodes); do
        grep -q "crew.hello from $node" "$out" || { echo "FAIL: nothing from $node"; cat "$out"; exit 1; }
    done
    echo "ok: the host heard each node's crew.hello over its channel"
    # Back: the host publishes; each node hears it.
    pids=""
    for node in $(nodes); do
        compose exec -T "$node" sh -c "imux sub -t $node -n 1 crew.back > /tmp/back" &
        pids="$pids $!"
    done
    # Said again until each node has heard it: a hundred subscribers take
    # a while to start, and one not listening yet misses a single word.
    tries=0
    while :; do
        "$BIN/imux" pub -t "$SESSION" crew.back "from the host"
        left=0
        for pid in $pids; do kill -0 "$pid" 2>/dev/null && left=$((left + 1)); done
        [ "$left" -eq 0 ] && break
        tries=$((tries + 1))
        [ "$tries" -ge 120 ] && { echo "FAIL: $left nodes never heard the host"; exit 1; }
        sleep 2
    done
    wait
    for node in $(nodes); do
        compose exec -T "$node" grep -q "from the host" /tmp/back \
            || { echo "FAIL: $node did not hear the host"; exit 1; }
    done
    echo "ok: each node heard the host's crew.back"
    # A command in each node, from here, over the mesh.
    for node in $(nodes); do
        said=$(run "$node" hostname)
        [ "$(echo "$said" | tr -d '\r')" = "$node" ] || { echo "FAIL: run on $node said $said"; exit 1; }
    done
    echo "ok: a command ran in each node over the mesh"
    rm -f "$out"
}

# What the cluster costs, as markdown: each node's memory and CPU, the
# traffic between them over a minute of doing nothing (the mesh's own:
# events, keepalives, the channels), the host's session, and how long
# mesh.peers and a command on every node take.
measure() {
    count=$(nodes | wc -l)
    [ "$count" -gt 0 ] || { echo "no cluster: examples/cluster/cluster.sh up"; exit 1; }
    net() {
        $DOCKER stats --no-stream --format '{{.NetIO}}' $(compose ps -q) |
            awk '{ for (i = 1; i <= 3; i += 2) { v = $i; u = v; gsub(/[0-9.]/, "", u); gsub(/[^0-9.]/, "", v)
                   m = (u == "kB") ? 1e3 : (u == "MB") ? 1e6 : (u == "GB") ? 1e9 : 1; t += v * m } }
                 END { printf "%.0f", t }'
    }
    before=$(net); sleep 60; after=$(net)
    stats=$($DOCKER stats --no-stream --format '{{.MemUsage}} {{.CPUPerc}}' $(compose ps -q))
    mem=$(echo "$stats" | awk '{ v = $1; u = v; gsub(/[0-9.]/, "", u); gsub(/[^0-9.]/, "", v)
            m = (u == "KiB") ? 1/1024 : (u == "GiB") ? 1024 : 1; s += v * m; if (v * m > x) x = v * m }
            END { printf "%.1f MiB a node on average, %.1f at most, %.0f MiB in all", s / NR, x, s }')
    cpu=$(echo "$stats" | awk '{ gsub(/%/, "", $NF); s += $NF } END { printf "%.2f%% a node on average", s / NR }')
    host=$(ps -o rss= -p "$(pgrep -f "exe server -s $SESSION --" | head -1)" 2>/dev/null | awk '{ printf "%.1f MiB", $1 / 1024 }')
    start=$(date +%s%N); mesh_peers > /dev/null; peers_ms=$((($(date +%s%N) - start) / 1000000))
    start=$(date +%s%N)
    for node in $(nodes); do run "$node" true > /dev/null & done; wait
    all_ms=$((($(date +%s%N) - start) / 1000000))
    echo "### The cluster: $count nodes"
    echo
    echo "| | |"
    echo "|---|---|"
    echo "| memory | $mem |"
    echo "| CPU, idle | $cpu |"
    echo "| traffic, idle | $(( (after - before) / count )) bytes a node in a minute, both ways |"
    echo "| the host's session | ${host:-?} |"
    echo "| mesh.peers | $peers_ms ms |"
    echo "| a command on every node at once | $all_ms ms |"
}

down() {
    "$BIN/imux" kill -t "$SESSION" >/dev/null 2>&1 || true
    [ -f "$CLUSTER/compose.yaml" ] && compose down -t 1 2>&1 | grep -v 'Container\|Network' || true
}

case "${1:-}" in
    up) shift; up "$@" ;;
    test) test_cluster ;;
    run) shift; run "$@" ;;
    measure) measure ;;
    down) down ;;
    *) sed -n '2,15p' "$0"; exit 2 ;;
esac
