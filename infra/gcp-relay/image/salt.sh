#!/bin/bash
# Applies /tmp/salt to this machine, then removes Salt.
set -euo pipefail
export DEBIAN_FRONTEND=noninteractive

repo=https://packages.broadcom.com/artifactory/saltproject-deb
key=/etc/apt/keyrings/salt.asc
install -d -m 0755 /etc/apt/keyrings
curl -fsSL -o "$key" https://packages.broadcom.com/artifactory/api/security/keypair/SaltProjectKey/public
echo "deb [signed-by=$key arch=amd64] $repo stable main" > /etc/apt/sources.list.d/salt.list
printf 'Package: salt-*\nPin: version %s.*\nPin-Priority: 1001\n' "$SALT_VERSION" \
  > /etc/apt/preferences.d/salt
apt-get update -q
apt-get install -qy --no-install-recommends salt-common

salt-call --local --file-root=/tmp/salt --retcode-passthrough state.apply

apt-get purge -qy --autoremove salt-common
rm -rf /tmp/salt /etc/salt /var/cache/salt /var/log/salt /opt/saltstack \
  "$key" /etc/apt/sources.list.d/salt.list /etc/apt/preferences.d/salt
apt-get clean
