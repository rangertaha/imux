# A cluster node: imux and imux-mesh run from the host's build, mounted
# read-only at /opt/imux (examples/cluster/cluster.sh); nothing built here.
FROM debian:trixie-slim
RUN apt-get update && apt-get install -y --no-install-recommends procps \
 && rm -rf /var/lib/apt/lists/*
ENV PATH=/opt/imux:$PATH IMUX_DIR=/tmp/imux HOME=/tmp
WORKDIR /tmp
