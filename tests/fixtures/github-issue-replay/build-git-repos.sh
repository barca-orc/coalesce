#!/bin/sh
# Builds the small git repos that cases 09, 10 and 11 read. Same input, same SHAs.
# Run from the folder that holds cases/.
set -eu
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME="Robin Tide" GIT_AUTHOR_EMAIL="" GIT_COMMITTER_NAME="Robin Tide" GIT_COMMITTER_EMAIL=""
export GIT_AUTHOR_DATE="2026-01-01T00:00:00Z" GIT_COMMITTER_DATE="2026-01-01T00:00:00Z"

start() {
    cd "$top/$1"
    rm -rf repo
    git init -q --template= --object-format=sha1 -b trunk repo
    cd repo
    mkdir -p tidepool tests
    : > tidepool/__init__.py
    printf 'Tidepool example.\n' > README.txt
}
save() { git add -A && git commit -q -m "$1"; }

top=$(pwd)

start 09-renamed-test-file
printf 'kelp\ncoral\n' > tests/names.txt
cat > tests/test_reef.py <<'PY'
from pathlib import Path


def test_names_are_read():
    names = (Path(__file__).parent / "names.txt").read_text().split()
    assert names == ["kelp", "coral"]
PY
save "start"
mkdir tests/unit
git mv tests/test_reef.py tests/unit/test_reef.py
save "move the reef test into tests/unit"

start 10-deleted-module
printf 'DEPTH = 4\n' > tidepool/coral.py
printf 'DEPTH = 2\n' > tidepool/kelp.py
cat > tests/test_reef.py <<'PY'
from tidepool import coral


def test_reef_depth():
    assert coral.DEPTH == 4
PY
save "start"
git rm -q tidepool/coral.py
save "remove the unused coral helpers"

start 11-two-commit-pr
printf 'DEPTH = 2\n' > tidepool/kelp.py
save "start"
cat > tidepool/whelk.py <<'PY'
def spiral(turns):
    return turns * 2
PY
cat > tests/test_whelk.py <<'PY'
from tidepool import whelk


def test_whelk_spiral():
    assert whelk.spiral(3) == 9
PY
save "add whelk helpers"
printf 'Whelks live here too.\n' >> README.txt
save "mention whelks in the README"

cd "$top"
for id in 09-renamed-test-file 10-deleted-module 11-two-commit-pr; do
    rm -rf "$id/repo/.git/logs"
    echo "$id base $(git -C "$id/repo" rev-list --max-parents=0 HEAD) head $(git -C "$id/repo" rev-parse HEAD)"
done
