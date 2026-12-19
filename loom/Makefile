# make -C loom install: builds the web board (when web/ exists) and the binary, installs to ~/.local/bin.
PREFIX ?= $(HOME)/.local
WEB := ../web
CARGO ?= cargo
# `loom lock run heavy` points CARGO_TARGET_DIR at a shared build root; install from where cargo really built.
TARGET_DIR ?= $(or $(CARGO_TARGET_DIR),target)

.PHONY: build web install test neutral clean

build: web
	$(CARGO) build --release --locked

web:
	@if [ -f $(WEB)/package.json ]; then pnpm -C $(WEB) install --frozen-lockfile && pnpm -C $(WEB) build; \
	else echo "no $(WEB)/package.json yet: building without the web board"; fi

# LOOM-285: a new loom without your config would start an empty database at the default path while yours sits
# elsewhere. Import the config first (`loom config import FILE`), or FORCE=1.
install: build
	@p="$$($(TARGET_DIR)/release/loom --json config path 2>/dev/null)"; \
	if [ -z "$(FORCE)" ] && echo "$$p" | grep -q '"exists":false' && echo "$$p" | grep -q '"db_exists":false' && ! echo "$$p" | grep -q '"other_dbs":\[\]'; then \
	  echo "make install: no loom config yet, but another loom database exists ($$p). Run \`$(TARGET_DIR)/release/loom config import <your config>\` first, or FORCE=1." >&2; exit 1; fi
	install -d $(PREFIX)/bin
	install -m 0755 $(TARGET_DIR)/release/loom $(PREFIX)/bin/loom
	@# ITEM-745: on macOS the hardened runtime keeps another program of the same user from loading code into loom
	@# (DYLD_INSERT_LIBRARIES) to answer the owner's Touch ID check for it.
	@if command -v codesign >/dev/null 2>&1; then codesign -s - -f -o runtime $(PREFIX)/bin/loom || { echo "make install: codesign failed, so loom runs without the hardened runtime" >&2; exit 1; }; fi
	@# Records the install: loom's own merged PRs it contains are in prod (repos without QA finish here).
	@# ITEM-483: a failure is said, never swallowed: an unrecorded install left loom's own items short of Done.
	-@$(PREFIX)/bin/loom release installed --rev HEAD --dir .. || echo "make install: the install was not recorded, so its items stay short of Done (see above)" >&2
	@# ITEM-246: every Claude config dir gets the plugin this binary was built with.
	-@$(PREFIX)/bin/loom plugin update || true

test: neutral
	$(CARGO) test --locked --features test-fault

# No org, product or person names in loom's code, tests or docs: they belong in the user's config.
neutral:
	../scripts/check-neutral.sh

clean:
	$(CARGO) clean
