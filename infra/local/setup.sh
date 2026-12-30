#!/bin/bash
# Sets this machine's imux up as a node of a mesh with a CA of its own: the
# CA made if there is none, this node certified by it, the mesh joined.
#
#   ./setup.sh NAME [RELAY...]
#
# NAME is this node's name; each RELAY an address of `tofu output
# relays` in ../gcp-relay. Run again to renew the certificate or change the
# relays. From the environment:
#
#   SESSION   a running session, to do it in [the one this runs in, else 0]
#   ROLE      what this node may do on others: none, viewer, operator, admin
#             [operator]
#   MOST      the most any certified node may do here [viewer]
#   CA_ARGS   options for the CA's key, on a YubiKey for one:
#             "--pkcs11 /usr/lib/x86_64-linux-gnu/libykcs11.so --slot 9c"
set -euo pipefail

name=${1:?usage: setup.sh NAME [RELAY...]}
shift
role=${ROLE:-operator}
most=${MOST:-viewer}
target=()
[ -z "${SESSION:-}" ] || target=(-t "$SESSION")
# (${a[@]+"${a[@]}"}: bash 3.2, macOS's, takes an empty array for unset.)
read -ra ca_args <<< "${CA_ARGS:-}"

ca=${XDG_STATE_HOME:-$HOME/.local/state}/imux/mesh/ca
root_file=$ca/root.pub

imux panes ${target[@]+"${target[@]}"} > /dev/null || {
  echo "setup.sh: start a session first (imux new), or name one: SESSION=NAME" >&2
  exit 1
}

if [ ! -e "$ca/ca.cert" ]; then
  made=$(imux mesh ca init ${ca_args[@]+"${ca_args[@]}"})
  sed -n 's/^root = "\(.*\)"$/\1/p' <<< "$made" > "$root_file"
  echo "made a CA: $ca"
fi
if [ ! -s "$root_file" ]; then
  echo "setup.sh: $root_file: put the CA's root key there, as ca init printed it" >&2
  exit 1
fi
root=$(< "$root_file")

chain=$(mktemp)
trap 'rm -f "$chain"' EXIT
id=$(imux mesh id)
imux mesh ca sign node "$name" --key "$id" --role "$role" ${ca_args[@]+"${ca_args[@]}"} > "$chain"

relays=()
for relay in "$@"; do relays+=(--relay "$relay"); done
imux mesh enable
# The mesh answers a moment after it is switched on.
for _ in $(seq 20); do
  imux call ${target[@]+"${target[@]}"} mesh.peers '{}' > /dev/null 2>&1 && break
  sleep 0.5
done
imux mesh join ${target[@]+"${target[@]}"} --ca-root "$root" --ca-most "$most" \
  --chain "$chain" ${relays[@]+"${relays[@]}"}

echo
echo "$name is $id"
echo "for ../gcp-relay/relay.tfvars:"
echo "ca_root = \"$root\""
