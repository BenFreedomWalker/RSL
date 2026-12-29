CARGO ?= cargo
PREFIX ?= /usr/local

.PHONY: all release check clean install

all:
	$(CARGO) build

release:
	$(CARGO) build --release

check:
	$(CARGO) check

clean:
	$(CARGO) clean

install: release
	install -Dm755 target/release/rsl $(DESTDIR)$(PREFIX)/bin/rsl
