#!/bin/sh
# Install the extracted files for the current user without building anything.
set -eu
cd "$(dirname "$0")"
bin="$HOME/.local/bin/idmix"
share="$HOME/.local/share"
install -Dm755 idmix "$bin"
install -Dm644 io.github.idmix.svg "$share/icons/hicolor/scalable/apps/io.github.idmix.svg"
mkdir -p "$share/applications"
# Desktop entries escape first as Exec arguments, then as string values.
IDMIX_BIN="$bin" awk '
    /^Exec=/ {
        path = ENVIRON["IDMIX_BIN"]
        printf "Exec=\""
        for (i = 1; i <= length(path); i++) {
            c = substr(path, i, 1)
            if (c == "\\") printf "\\\\\\\\"
            else if (index("\"`$", c)) printf "\\\\%s", c
            else if (c == "%") printf "%%%%"
            else printf "%s", c
        }
        print "\""
        next
    }
    { print }
' io.github.idmix.desktop > "$share/applications/io.github.idmix.desktop"
update-desktop-database "$share/applications" 2>/dev/null || true
gtk-update-icon-cache -q "$share/icons/hicolor" 2>/dev/null || true
printf 'Installed %s\n' "$bin"
