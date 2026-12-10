#!/usr/bin/env bash
# Regenerates assets/icons/WhiteSur from upstream, keeping only what Linder uses.
#
#   ./assets/icons/update-whitesur.sh            # clone upstream at the pinned commit
#   WHITESUR_SRC=/path/to/checkout ./assets/icons/update-whitesur.sh   # reuse a checkout
#
# Needs: bash, git, python3, and `gtk-update-icon-cache` (upstream's installer calls it;
# on Arch it comes with gtk3). What is kept: the whole places, mimes and devices directories
# (scalable and symbolic) and the icons listed in whitesur-keep.txt. Everything else in the
# theme (apps, animations, preferences, raster sizes, other action icons...) is left out.
set -euo pipefail

PIN=73d8040da51a9ed74e47c7366e7e9ff437601a5c
UPSTREAM=https://github.com/vinceliuice/WhiteSur-icon-theme.git

here="$(cd "$(dirname "$0")" && pwd)"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

if [[ -n "${WHITESUR_SRC:-}" ]]; then
  src="$WHITESUR_SRC"
else
  src="$work/src"
  git clone --quiet "$UPSTREAM" "$src"
  git -C "$src" checkout --quiet "$PIN"
fi
commit="$(git -C "$src" rev-parse HEAD)"
if [[ "$commit" != "$PIN" ]]; then
  echo "warning: building from $commit, not the pinned $PIN" >&2
fi

# Upstream's installer assembles the theme (sources plus the alias symlinks) into a directory.
bash "$src/install.sh" -d "$work/out" >/dev/null

python3 - "$work/out/WhiteSur" "$here/WhiteSur" "$here/whitesur-keep.txt" "$src" <<'PY'
import os, re, shutil, sys

built, dest, keep_file, src = sys.argv[1:5]
FULL_DIRS = [
    "places/scalable", "places/symbolic",
    "mimes/scalable", "mimes/symbolic",
    "devices/scalable", "devices/symbolic",
]

shutil.rmtree(dest, ignore_errors=True)
os.makedirs(dest)

kept = []
for d in FULL_DIRS:
    shutil.copytree(os.path.join(built, d), os.path.join(dest, d), symlinks=True)
    kept.append(d)

for line in open(keep_file):
    line = line.split("#", 1)[0].strip()
    if not line:
        continue
    directory, names = line.split(":", 1)
    os.makedirs(os.path.join(dest, directory), exist_ok=True)
    for name in names.split():
        # Follow symlinks so the kept file is real even if upstream aliases it.
        shutil.copy2(os.path.join(built, directory, name + ".svg"),
                     os.path.join(dest, directory, name + ".svg"))
    if directory not in kept:
        kept.append(directory)

# Alias links that point at icons we did not keep would dangle; remove them.
removed = 0
for root, _dirs, files in os.walk(dest):
    for f in files:
        p = os.path.join(root, f)
        if os.path.islink(p) and not os.path.exists(p):
            os.unlink(p)
            removed += 1
print(f"removed {removed} dangling alias links")

# index.theme: keep the header and only the sections of kept directories.
text = open(os.path.join(built, "index.theme")).read()
header, *sections = re.split(r"(?m)^(?=\[)", text)
out = []
for sec in sections:
    name = sec.split("]", 1)[0][1:]
    if name == "Icon Theme":
        sec = re.sub(r"(?m)^Directories=.*$", "Directories=" + ",".join(sorted(kept)), sec)
        sec = re.sub(r"(?m)^ScaledDirectories=.*\n", "", sec)
        out.append(sec)
    elif name in kept:
        out.append(sec if sec.endswith("\n\n") else sec.rstrip("\n") + "\n\n")
open(os.path.join(dest, "index.theme"), "w").write(header + "".join(out))

for f in ("COPYING", "AUTHORS"):
    shutil.copy2(os.path.join(src, f), os.path.join(dest, f))
PY

commit_date="$(git -C "$src" log -1 --format=%cd --date=short)"
cat > "$here/NOTICE-whitesur.md" <<NOTICE
# WhiteSur icon theme

The icons in \`WhiteSur/\` come from the WhiteSur icon theme by Vince Liuice,
<https://github.com/vinceliuice/WhiteSur-icon-theme>, licensed under the GNU General Public
License v3.0 (see \`WhiteSur/COPYING\` and \`WhiteSur/AUTHORS\`).

- Upstream commit: \`$commit\` ($commit_date)
- Modified: this is a pruned copy. Only the places, mimes and devices icons and the icons listed
  in \`whitesur-keep.txt\` are included, and \`index.theme\` lists only the directories that remain.
  Regenerate it with \`update-whitesur.sh\`; do not edit the icons by hand.

This directory is not covered by the project's own copyright notices.
NOTICE
du -sh "$here/WhiteSur"
