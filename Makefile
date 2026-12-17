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
# One program: its extensions are part of it (imux mesh, imux store, …).
PROGRAMS := imux
# The programs they were before, taken away by uninstall.
FORMER := imux-dag imux-agents imux-fleet imux-store imux-search imux-mesh

.DEFAULT_GOAL := help
.PHONY: docs-check cli-reference help casts cluster-cast video shots build release systemd example examples-list run attach ls demo test test-imux clippy fmt fmt-check bench \
        check doc deny install uninstall examples clean dist cluster cluster-test cluster-measure cluster-down \
        book diagrams ctm-shots help-check perf-gate

##@ General

help: ## Show this help
	@awk 'BEGIN { FS = ":.*##"; \
		printf "Usage: make \033[36m<target>\033[0m [VAR=value]\n" } \
		/^##@/ { printf "\n\033[1m%s\033[0m\n", substr($$0, 5) } \
		/^[a-zA-Z0-9_-]+:.*?##/ { \
			printf "  \033[36m%-12s\033[0m %s\n", $$1, $$2 }' \
		$(MAKEFILE_LIST)
	@printf "\n\033[1mVariables\033[0m\n"
	@printf "  PREFIX=%s  SESSION=%s  ARGS=%s\n" \
		"$(PREFIX)" "$(SESSION)" "$(ARGS)"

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

ctm-shots: ## Draw the book's ctm pictures and widget keys again
	$(CARGO) run -q -p ctm-app --example docshots

# The docs' graphics are SVG only: any other image under docs/, or one
# the README or a page links to, refused. The one exception is a video
# recorded with OBS (make video): an MP4 in docs/video/, played by a page.
IMAGES := png|jpe?g|gif|webp|avif|bmp|mp4|webm|mov
docs-check: ## Check every imux command the book shows against the program
	$(CARGO) build -q -p imux
	python3 docs/reference/check.py target/debug/imux

cli-reference: ## Write docs/reference/cli.md from imux's own help
	$(CARGO) build -q -p imux
	python3 docs/reference/cli.py target/debug/imux

images: ## Check the docs hold only SVG images, no Mermaid (make diagrams)
	@found=$$(git ls-files docs README.md | grep -iE '\.($(IMAGES))$$' | grep -vE '^docs/video/[^/]+\.mp4$$' || true); \
	linked=$$(git ls-files README.md 'docs/*.md' 'docs/**/*.md' | xargs grep -noiE '(\]\(|src=")[^)"]+\.($(IMAGES))[)"]' | grep -viE '(\]\(|src=")[^)"/]+\.mp4[)"]' || true); \
	mermaid=$$(git ls-files README.md 'docs/*.md' 'docs/**/*.md' | xargs grep -nE '^(```|:::)\{?mermaid' || true); \
	if [ -n "$$found$$linked$$mermaid" ]; then echo "the docs' images are SVG only, drawn by docs/diagrams/make.py:"; echo "$$found"; echo "$$linked"; echo "$$mermaid"; exit 1; fi

book: ## Build the book into target/book (needs docs/requirements.txt)
	python3 -m sphinx -W --keep-going -b html docs target/book

book-links: ## Check the book's outside links (network; not in CI)
	python3 -m sphinx -q -b linkcheck docs target/book-links
	@echo "open target/book/index.html"

diagrams: ## Draw the book's diagrams again, docs/diagrams/*.svg
	python3 docs/diagrams/make.py

##@ Run

run: build ## Restart SESSION (dev) on this build, layout kept (ARGS=--fresh)
	@if [ -n "$$IMUX" ]; then echo "make run: run it outside imux (it ends the session, this pane too)" >&2; exit 1; fi
	@$(CARGO) run -q -p imux -- kill --keep -t $(SESSION) 2>/dev/null || true
	@$(CARGO) run -q -p imux -- new -s $(SESSION) $(ARGS)

attach: build ## Attach to the running session SESSION
	$(CARGO) run -q -p imux -- attach -t $(SESSION)

ls: build ## List live and saved sessions
	$(CARGO) run -q -p imux -- ls

demo: build ## Watch a walk through imux: 10 workspaces, many panes (tmux)
	python3 contrib/demo/demo.py target/debug

##@ Quality

test: ## Run every workspace test, and the vendored crates' own
	$(CARGO) test --workspace
	$(CARGO) test --manifest-path vendor/vt100/Cargo.toml --target-dir target/vendor
	$(CARGO) test --manifest-path vendor/libp2p-stream/Cargo.toml --target-dir target/vendor
	$(CARGO) test --manifest-path vendor/rune/Cargo.toml --target-dir target/vendor --lib imux_budget

test-imux: ## Run the imux crate's tests only
	$(CARGO) test -p imux

clippy: ## Lint the workspace with warnings as errors
	$(CARGO) clippy --workspace --all-targets -- -D warnings

# Not --all: that takes in path dependencies too, the vendored crates,
# whose code stays as released (vendor/README.md).
fmt: ## Format the code
	$(CARGO) fmt

fmt-check: ## Check formatting without changing files
	$(CARGO) fmt -- --check

deny: ## Audit dependencies with cargo-deny (needs cargo-deny installed)
	$(CARGO) deny check

check: fmt-check help-check clippy test ## Format, help widths, clippy, tests

help-check: ## Fail on a help line over 80 (`make help` or its source)
	@$(MAKE) --no-print-directory help | sed 's/\x1b\[[0-9;]*m//g' \
		| awk 'length($$0) > 80 { print "make help: " $$0; bad = 1 } \
			END { exit bad }'
	@awk '/##/ && length($$0) > 80 { print FILENAME ":" FNR ": over 80"; \
		bad = 1 } END { exit bad }' $(MAKEFILE_LIST)

bench: release ## Throughput and load benchmarks (needs python3 and tmux)
	python3 bench/throughput.py $(abspath $(BIN))
	python3 bench/load.py $(abspath $(BIN))

casts: ## Record the docs' terminal recordings again (needs tmux)
	$(CARGO) build -p imux
	python3 docs/casts/record.py target/debug

shots: ## Take the docs' screenshots again, docs/img/*.svg (needs tmux)
	$(CARGO) build -p imux
	python3 docs/shots/shoot.py target/debug

perf-gate: ## CI's performance gates: idle CPU, flood, draw, key-to-frame, RSS
	$(CARGO) build --release -p imux
	python3 bench/gate.py $(abspath $(BIN))

##@ Cluster

NODES ?= 3

cluster: ## NODES containers (default 3), mesh nodes of session `cluster`
	examples/cluster/cluster.sh up $(NODES)

cluster-test: ## Channels both ways and commands across the running cluster
	examples/cluster/cluster.sh test

cluster-measure: ## Memory, CPU, traffic and timings of the running cluster
	examples/cluster/cluster.sh measure

cluster-down: ## Stop the cluster and its host session
	examples/cluster/cluster.sh down

cluster-cast: ## Record docs/casts/cluster.svg (a cluster of its own, docker)
	$(CARGO) build -p imux
	python3 docs/casts/record.py target/debug cluster

video: ## Record SCENE (agents, tour) with OBS into docs/video
	$(CARGO) build -p imux
	python3 docs/video/record.py target/debug $(or $(SCENE),agents) docs/video

##@ Install

install: release ## Install imux to BINDIR (default ~/.local/bin)
	@for program in $(PROGRAMS); do \
		install -Dm755 target/release/$$program $(BINDIR)/$$program && echo "installed $(BINDIR)/$$program"; \
	done

systemd: install ## Install the systemd user unit (then enable imux@SESSION)
	install -Dm644 contrib/systemd/imux@.service $(or $(XDG_CONFIG_HOME),$(HOME)/.config)/systemd/user/imux@.service
	systemctl --user daemon-reload
	@echo "systemctl --user enable --now imux@$(SESSION)   # then: imux attach -t $(SESSION)"

uninstall: ## Remove imux (and the programs it was before) from BINDIR
	rm -f $(addprefix $(BINDIR)/,$(PROGRAMS) $(FORMER))

examples: ## Copy the example Rune scripts to ~/.config/imux (no overwrite)
	mkdir -p $(CONFIG)/plugins
	cp -n examples/rune/init.rn $(CONFIG)/ || true
	cp -n examples/rune/plugins/*.rn examples/rune/plugins/*.py $(CONFIG)/plugins/ || true
	@echo "scripts in $(CONFIG)"

##@ Housekeeping

clean: ## Remove build artifacts
	$(CARGO) clean
