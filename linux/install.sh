#!/bin/bash
# Builds Isobront and installs it for the current user. "--uninstall" removes it.
# Isobront was called VS Studio until December 2026: the programs from then are
# removed, and their songs, mixes and settings get the folders of today.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
data=${XDG_DATA_HOME:-$HOME/.local/share}
config=${XDG_CONFIG_HOME:-$HOME/.config}
bin=$HOME/.local/bin
files=(
  "$bin/isobront" "$bin/isobrontctl"
  "$data/applications/isobront.desktop"
  "$data/icons/hicolor/scalable/apps/isobront.svg"
  "$bin/isobront-tracker"
)
earlier=(
  "$bin/vs-studio" "$bin/vsctl"
  "$data/applications/vs-studio.desktop"
  "$data/icons/hicolor/scalable/apps/vs-studio.svg"
  "$bin/vs-tracker"
)
if [[ ${1:-} == --uninstall ]]; then
  rm -f -- "${files[@]}" "${earlier[@]}"
  echo "Removed Isobront."
  exit
fi
# An open window would go on with the folders that get their new name below.
earlier_is_closed() {
  if pgrep -u "$(id -u)" -x vs-studio > /dev/null; then
    echo "VS Studio is open. Save its song, close it, and install again." >&2
    exit 1
  fi
}
earlier_is_closed
(cd "$here" && cargo build --release --locked)
earlier_is_closed
install -Dm755 "$here/target/release/isobront" "${files[0]}"
install -Dm755 "$here/target/release/isobrontctl" "${files[1]}"
install -Dm644 "$here/desktop/isobront.desktop" "${files[2]}"
# The launcher may not have ~/.local/bin on its path.
sed -i "s|^Exec=isobront|Exec=\"$bin/isobront\"|" "${files[2]}"
install -Dm644 "$here/desktop/isobront.svg" "${files[3]}"
install -Dm755 "$here/target/release/isobront-tracker" "${files[4]}"
printf 'Installed %s\n' "${files[@]}"
rm -f -- "${earlier[@]}"
for base in "$data" "$config"; do
  # A link to another place stays as it is: Isobront follows it.
  [[ -d $base/vs-studio && ! -L $base/vs-studio ]] || continue
  if [[ -e $base/isobront ]]; then
    echo "Isobront uses $base/isobront. There are files of VS Studio in $base/vs-studio too."
  else
    mv -- "$base/vs-studio" "$base/isobront"
    ln -s isobront "$base/vs-studio" # for paths from before
    echo "Moved $base/vs-studio to $base/isobront"
  fi
done
