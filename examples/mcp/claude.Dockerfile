# A Claude Code agent's workshop: the CLI and what it searches with, run
# as an unprivileged user. Its credential comes from the environment
# (CLAUDE_CODE_OAUTH_TOKEN, from `claude setup-token`), never the image.
FROM node:22-alpine
RUN apk add --no-cache git ripgrep bash \
 && npm install -g @anthropic-ai/claude-code \
 && npm cache clean --force
USER node
WORKDIR /work
CMD ["sleep", "infinity"]
