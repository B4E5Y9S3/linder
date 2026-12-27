# Installing Linder. Nothing here is needed to run it from a checkout (`cargo run -p linder-app`).
#
#   make                       build in release mode
#   sudo make install          install under /usr/local
#   make install PREFIX=$HOME/.local
#   make install DESTDIR=pkg PREFIX=/usr     for packaging
#   sudo make uninstall
#
# `make install PROFILE=debug` installs the debug build, which is quicker to make.

APP_ID  := io.github.B4E5Y9S3.Linder
PREFIX  ?= /usr/local
DESTDIR ?=
PROFILE ?= release
CARGO   ?= cargo

BIN      := target/$(PROFILE)/linder
ICON_SRC := assets/icons/WhiteSur-filemanager-icons
SHARE    := $(DESTDIR)$(PREFIX)/share

ifeq ($(PROFILE),release)
CARGO_FLAGS := --release
else
CARGO_FLAGS :=
endif

.PHONY: all build install install-files uninstall bundle

all: build

build:
	$(CARGO) build --locked $(CARGO_FLAGS) -p linder-app

# Packages (.deb, .rpm, AppImage, Arch) of the release build, in target/release/bundle/.
bundle: build
	./packaging/bundle.sh

install: build install-files

# Installs what is already built, without building: for packaging.
install-files:
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/linder
	install -Dm644 data/$(APP_ID).desktop $(SHARE)/applications/$(APP_ID).desktop
	install -Dm644 data/icons/hicolor/scalable/apps/$(APP_ID).svg \
		$(SHARE)/icons/hicolor/scalable/apps/$(APP_ID).svg
	install -d $(SHARE)/dbus-1/services
	sed 's|@BINDIR@|$(PREFIX)/bin|' data/$(APP_ID).FileManager1.service.in >$(SHARE)/dbus-1/services/$(APP_ID).FileManager1.service
	sed 's|@BINDIR@|$(PREFIX)/bin|' data/org.freedesktop.impl.portal.desktop.linder.service.in >$(SHARE)/dbus-1/services/org.freedesktop.impl.portal.desktop.linder.service
	install -Dm644 data/linder.portal $(SHARE)/xdg-desktop-portal/portals/linder.portal
	install -d $(SHARE)/linder/icons
	cp -R $(ICON_SRC) $(SHARE)/linder/icons/
	install -Dm644 assets/icons/NOTICE-whitesur.md $(SHARE)/linder/icons/NOTICE-whitesur.md
	install -Dm644 LICENSE $(SHARE)/licenses/linder/LICENSE 2>/dev/null || true
ifeq ($(DESTDIR),)
	-update-desktop-database $(SHARE)/applications 2>/dev/null
	-gtk-update-icon-cache -q -t $(SHARE)/icons/hicolor 2>/dev/null
endif
	@echo "Installed. To make it the default for folders:"
	@echo "  xdg-mime default $(APP_ID).desktop inode/directory"

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/linder
	rm -f $(SHARE)/applications/$(APP_ID).desktop
	rm -f $(SHARE)/icons/hicolor/scalable/apps/$(APP_ID).svg
	rm -f $(SHARE)/dbus-1/services/$(APP_ID).FileManager1.service
	rm -f $(SHARE)/dbus-1/services/org.freedesktop.impl.portal.desktop.linder.service $(SHARE)/xdg-desktop-portal/portals/linder.portal
	rm -rf $(SHARE)/linder
	rm -rf $(SHARE)/licenses/linder
ifeq ($(DESTDIR),)
	-update-desktop-database $(SHARE)/applications 2>/dev/null
	-gtk-update-icon-cache -q -t $(SHARE)/icons/hicolor 2>/dev/null
endif
