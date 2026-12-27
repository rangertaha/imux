#!/bin/sh
# Two mesh nodes on networks that cannot reach each other, joined only
# through a hub on both, in containers:
#
#   examples/cluster/hub-test.sh     # start it, check it, stop it
#
# Checked: a command run on the other node, its services and its
# network's reached through `imux mesh proxy`, 20 MB through the hub, a
# port not listed refused; then all of it again once the hub was
# restarted, and once a node lost its network. Keys and configs are its
# own, in $HUB (target/cluster-hub). It needs docker compose and curl.
# CLUSTER_BIN: a folder holding an imux already built, as cluster.sh's.
set -eu
cd "$(dirname "$0")/../.."
ROOT=$PWD
HUB=${HUB:-$ROOT/target/cluster-hub}
BIN=${CLUSTER_BIN:-$ROOT/target/debug}
DOCKER=${DOCKER:-docker}
A=172.31.241 B=172.31.242
compose() { $DOCKER compose -p imux-hub -f "$HUB/compose.yaml" "$@"; }
fail() {
    echo "FAIL: $*"
    for node in hub a b; do
        echo "--- $node"
        compose exec -T "$node" sh -c 'cat /tmp/imux/*.log' || true
        compose exec -T "$node" imux call -t "$node" mesh.peers '{}' || true
    done
    exit 1
}

[ -n "${CLUSTER_BIN:-}" ] || cargo build -q -p imux
rm -rf "$HUB"
for node in hub a b; do
    mkdir -p "$HUB/$node/config/imux/extensions"
    printf 'command = ["imux", "mesh"]\nrole = "admin"\n' > "$HUB/$node/config/imux/extensions/mesh.toml"
done
# Its key as systemd would give it: the node reads it there, and so do its
# commands, which then go through the node and are not one of their own.
id_of() { "$BIN/imux" mesh --key "$HUB/$1/imux-mesh-node" id 2>/dev/null; }
hub=$(id_of hub) a=$(id_of a) b=$(id_of b)
LISTEN='listen = ["/ip4/0.0.0.0/udp/4001/quic-v1"]'
# The hub lists its nodes, with no rights on it; each node knows the other
# by its ID alone.
cat > "$HUB/hub/config/imux/mesh.toml" <<TOML
$LISTEN
relay = true
[peer.a]
id = "$a"
role = "none"
[peer.b]
id = "$b"
role = "none"
TOML
cat > "$HUB/a/config/imux/mesh.toml" <<TOML
$LISTEN
relays = ["/ip4/$A.2/udp/4001/quic-v1/p2p/$hub"]
[peer.b]
id = "$b"
TOML
cat > "$HUB/b/config/imux/mesh.toml" <<TOML
$LISTEN
relays = ["/ip4/$B.2/udp/4001/quic-v1/p2p/$hub"]
[peer.a]
id = "$a"
role = "operator"
[forward]
allow = ["localhost:8080", "web:8080"]
role = "operator"
TOML
# A web server of the image's own perl: its name, or /big.
cat > "$HUB/web.pl" <<'PERL'
use IO::Socket::INET;
$SIG{CHLD} = 'IGNORE';
my $server = IO::Socket::INET->new(LocalPort => 8080, Listen => 50, ReuseAddr => 1) or die $!;
while (my $client = $server->accept) {
    if (fork) { close $client; next }
    my $asked = <$client>;
    while (<$client>) { last if /^\r?\n$/ }
    my $body = "hello from $ARGV[0]\n";
    if ($asked =~ m{/big}) { local $/; open my $big, '<', '/hub/big' or die; $body = <$big> }
    print $client "HTTP/1.0 200 OK\r\nContent-Length: " . length($body) . "\r\n\r\n$body";
    exit;
}
PERL
head -c 20000000 /dev/urandom > "$HUB/big"
service() {
    cat <<YAML
  $1:
    build: {context: $ROOT/examples/cluster, args: {CLAUDE: "0"}}
    image: imux-cluster-node:plain
    hostname: $1
    user: "$(id -u):$(id -g)"
    init: true
    command: $2
    environment: {XDG_CONFIG_HOME: /hub/$1/config, XDG_STATE_HOME: /tmp/state, CREDENTIALS_DIRECTORY: /hub/$1}
    volumes: ["$BIN:/opt/imux:ro", "$HUB:/hub:ro"]
    networks: {$3}
YAML
}
{
    echo "networks:"
    echo "  neta: {ipam: {config: [{subnet: $A.0/24, gateway: $A.1}]}}"
    echo "  netb: {ipam: {config: [{subnet: $B.0/24, gateway: $B.1}]}}"
    echo "services:"
    service hub '["imux", "server", "-s", "hub"]' "neta: {ipv4_address: $A.2}, netb: {ipv4_address: $B.2}"
    service a '["imux", "server", "-s", "a"]' "neta: {ipv4_address: $A.3}"
    service b '["imux", "server", "-s", "b"]' "netb: {ipv4_address: $B.3}"
    service web '["perl", "/hub/web.pl", "web"]' "netb: {ipv4_address: $B.4}"
} > "$HUB/compose.yaml"

trap 'compose down -t 1 >/dev/null 2>&1' EXIT
trap 'exit 1' INT TERM
compose up -d --build --quiet-pull > "$HUB/up.log" 2>&1 || { cat "$HUB/up.log"; exit 1; }
compose exec -d b perl /hub/web.pl b

on_a() { compose exec -T a imux mesh -t a "$@"; }
get() { curl -s -m 30 -x "socks5h://$A.3:1080" "$@"; }
# A command run on b from a, tried for half a minute.
joined() {
    until=$(($(date +%s) + 30))
    until [ "$(on_a run b -- hostname 2>/dev/null | tr -d '\r')" = b ]; do
        [ "$(date +%s)" -lt "$until" ] || fail "$1: a runs nothing on b"
        sleep 0.5
    done
    echo "ok: $1, a ran a command on b"
}
proxied() {
    [ "$(get http://b.mesh:8080/)" = "hello from b" ] || fail "$1: b's own port, through the proxy"
    [ "$(get http://web:8080/)" = "hello from web" ] || fail "$1: b's network, through the proxy"
    echo "ok: $1, the proxy reached b and the network behind it"
}

# Nothing answers at b's address from a: what follows goes by the hub.
compose exec -T a timeout 3 bash -c "echo > /dev/tcp/$B.3/8080" 2>/dev/null &&
    fail "a reaches b with no hub: the networks are not apart"
joined "joined through the hub"
compose exec -d a imux mesh -t a proxy 1080 --bind 0.0.0.0 --via b
tries=0
until get -o /dev/null http://b.mesh:8080/; do
    tries=$((tries + 1))
    [ "$tries" -lt 40 ] || fail "the proxy never answered"
    sleep 0.25
done
proxied "joined through the hub"
get -o "$HUB/got" http://b.mesh:8080/big
cmp "$HUB/got" "$HUB/big" || fail "20 MB came changed"
echo "ok: 20 MB came whole"
get http://b.mesh:9999/ && fail "a port not listed was reached"
echo "ok: a port not listed is refused"
compose restart -t 1 hub >/dev/null 2>&1
joined "the hub restarted"
proxied "the hub restarted"
$DOCKER network disconnect imux-hub_netb "$(compose ps -q b)"
sleep 5
$DOCKER network connect --ip "$B.3" imux-hub_netb "$(compose ps -q b)"
joined "b's network back"
proxied "b's network back"
