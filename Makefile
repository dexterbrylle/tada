# Settings for this machine only, such as TADA_INSTALL_DIR or CARGO_HOME.
-include local.env
export

PATH := $(if $(CARGO_HOME),$(CARGO_HOME),$(HOME)/.cargo)/bin:$(PATH)

app:
	sh scripts/build-app.sh

# Installs this build into /Applications, or into TADA_INSTALL_DIR.
install:
	sh scripts/build-app.sh --install

# A signed .dmg that has not been notarized, to check the packaging.
dmg:
	sh scripts/release-dmg.sh --no-notarize

# The signed, notarized .dmg that goes on GitHub Releases.
release:
	sh scripts/release-dmg.sh

test:
	cargo test --locked
	cargo clippy --locked --all-targets -- -D warnings

# Redraws assets/Tada.icns, which is committed so a build doesn't need this.
icon:
	sh scripts/make-icon.sh

# Redraws the README screenshots from made-up numbers.
screenshot:
	rm -rf target/render
	cargo run --locked --example render -- target/render
	cp target/render/low-dark-icon.png docs/menubar.png
	cp target/render/low-dark-menu.png docs/menu.png

clean:
	cargo clean
	rm -rf dist

.PHONY: app install dmg release test icon screenshot clean
