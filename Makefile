# Settings for this machine only, such as TADA_INSTALL_DIR or CARGO_HOME.
-include local.env
export

PATH := $(if $(CARGO_HOME),$(CARGO_HOME),$(HOME)/.cargo)/bin:$(PATH)

app:
	sh scripts/build-app.sh

# Installs this build into /Applications, or into TADA_INSTALL_DIR.
install:
	sh scripts/build-app.sh --install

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

.PHONY: app install test icon screenshot clean
