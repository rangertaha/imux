# A cluster node: imux (its mesh too) runs from the host's build, mounted
# read-only at /opt/imux (examples/cluster/cluster.sh); nothing built here.
# CLAUDE=1 adds Claude Code, for agents run in the node: its credential
# comes from the environment (CLAUDE_CODE_OAUTH_TOKEN), never the image.
FROM debian:trixie-slim
ARG CLAUDE=0
RUN apt-get update && apt-get install -y --no-install-recommends procps ca-certificates \
 && if [ "$CLAUDE" = 1 ]; then \
      apt-get install -y --no-install-recommends nodejs npm git ripgrep \
      && npm install -g @anthropic-ai/claude-code && npm cache clean --force; \
    fi \
 && rm -rf /var/lib/apt/lists/*
ENV PATH=/opt/imux:$PATH IMUX_DIR=/tmp/imux HOME=/tmp
WORKDIR /tmp
