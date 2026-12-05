# imux — an i3 + tmux style terminal multiplexer.
#
# Every target documented with a trailing `## text` comment shows up in
# `make help`; `##@ Section` lines group them.

CARGO   ?= cargo
PREFIX  ?= $(HOME)/.local
BINDIR  ?= $(PREFIX)/bin
CONFIG  ?= $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/imux
SESSION ?= dev
ARGS    ?=

BIN     := target/release/imux
# Every program imux ships: the core and its extensions.
PROGRAMS := imux imux-dag imux-agents imux-fleet imux-store imux-search imux-mesh

.DEFAULT_GOAL := help
.PHONY: help casts shots build release systemd example examples-list run attach ls test test-imux clippy fmt fmt-check bench \
        check doc deny install uninstall examples clean dist cluster cluster-test cluster-down

##@ General

help: ## Show this help
	@awk 'BEGIN { FS = ":.*##"; printf "Usage: make \033[36m<target>\033[0m [VAR=value]\n" } \
		/^##@/ { printf "\n\033[1m%s\033[0m\n", substr($$0, 5) } \
		/^[a-zA-Z0-9_-]+:.*?##/ { printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2 }' $(MAKEFILE_LIST)
	@printf "\n\033[1mVariables\033[0m\n"
	@printf "  PREFIX=%s  SESSION=%s  ARGS=%s\n" "$(PREFIX)" "$(SESSION)" "$(ARGS)"

##@ Build

build: ## Build a debug binary
	$(CARGO) build -p imux

release: ## Build optimized binaries of every program in target/release
	$(CARGO) build --release $(addprefix -p ,$(PROGRAMS))

dist: ## Pack every program for a release in dist/ (TARGET=host triple)
	contrib/release/package.sh $(TARGET)

example: ## Run a ctm example (NAME=tutorial-1; see make examples-list)
	$(CARGO) run -q --example $(or $(NAME),tutorial-1)

examples-list: ## List the ctm examples
	@$(CARGO) run --example 2>&1 | sed -n 's/^    //p'

doc: ## Build the API docs and open them
	$(CARGO) doc --workspace --no-deps --open

##@ Run

run: build ## Start session SESSION from a debug build (ARGS: extra flags, e.g. ARGS=--fresh)
	$(CARGO) run -q -p imux -- new -s $(SESSION) $(ARGS)

attach: build ## Attach to the running session SESSION
	$(CARGO) run -q -p imux -- attach -t $(SESSION)

ls: build ## List live and saved sessions
	$(CARGO) run -q -p imux -- ls

##@ Quality

test: ## Run every workspace test
	$(CARGO) test --workspace

test-imux: ## Run the imux crate's tests only
	$(CARGO) test -p imux

clippy: ## Lint the workspace with warnings as errors
	$(CARGO) clippy --workspace --all-targets -- -D warnings

fmt: ## Format the code
	$(CARGO) fmt --all

fmt-check: ## Check formatting without changing files
	$(CARGO) fmt --all -- --check

deny: ## Audit dependencies with cargo-deny (needs cargo-deny installed)
	$(CARGO) deny check

check: fmt-check clippy test ## Everything CI should run: fmt-check, clippy, test

bench: release ## Throughput and load benchmarks (needs python3 and tmux)
	python3 bench/throughput.py $(abspath $(BIN))
	python3 bench/load.py $(abspath $(BIN))

casts: ## Record the docs' terminal recordings again (needs tmux)
	$(CARGO) build -p imux -p imux-dag -p imux-mesh -p imux-fleet -p imux-agents
	python3 docs/casts/record.py target/debug

shots: ## Take the docs' screenshots again, docs/img/*.svg (needs tmux)
	$(CARGO) build -p imux -p imux-dag
	python3 docs/shots/shoot.py target/debug

perf-gate: ## Performance gates CI runs: idle CPU, a flood, draw and key-to-frame times, memory
	$(CARGO) build --release -p imux
	python3 bench/gate.py $(abspath $(BIN))

##@ Cluster

NODES ?= 3

cluster: ## A cluster of NODES containers (default 3), each an imux mesh node joined over QUIC to session `cluster` here
	examples/cluster/cluster.sh up $(NODES)

cluster-test: ## Channels both ways and commands across the running cluster
	examples/cluster/cluster.sh test

cluster-down: ## Stop the cluster and its host session
	examples/cluster/cluster.sh down

##@ Install

install: release ## Install every program to BINDIR (default ~/.local/bin)
	@for program in $(PROGRAMS); do \
		install -Dm755 target/release/$$program $(BINDIR)/$$program && echo "installed $(BINDIR)/$$program"; \
	done

systemd: install ## Install the systemd user unit; then: systemctl --user enable --now imux@$(SESSION)
	install -Dm644 contrib/systemd/imux@.service $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/systemd/user/imux@.service
	systemctl --user daemon-reload
	@echo "systemctl --user enable --now imux@$(SESSION)   # then: imux attach -t $(SESSION)"

uninstall: ## Remove every program from BINDIR
	rm -f $(addprefix $(BINDIR)/,$(PROGRAMS))

examples: ## Copy the example Rune scripts to ~/.config/imux (keeps existing files)
	mkdir -p $(CONFIG)/plugins
	cp -n examples/rune/init.rn $(CONFIG)/ || true
	cp -n examples/rune/plugins/*.rn $(CONFIG)/plugins/ || true
	@echo "scripts in $(CONFIG)"

##@ Housekeeping

clean: ## Remove build artifacts
	$(CARGO) clean
