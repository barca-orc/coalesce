#!/bin/sh
# Builds the small git repos of the cases that delete files, have more than one commit, or are
# too large to commit as files. Same input, same SHAs. Run from the folder that holds cases/.
set -eu
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME="Robin Tide" GIT_AUTHOR_EMAIL="" GIT_COMMITTER_NAME="Robin Tide" GIT_COMMITTER_EMAIL=""
export GIT_AUTHOR_DATE="2026-01-01T00:00:00Z" GIT_COMMITTER_DATE="2026-01-01T00:00:00Z"

start() {
    cd "$top/cases/$1"
    rm -rf repo
    git init -q --template= --object-format=sha1 -b trunk repo
    cd repo
    mkdir -p billing reports shipping tests utils
    printf 'WIDTH = 80\n' > reports/summary.py
    printf "TITLE = 'Weekly'\n" > reports/names.py
}
save() { git add -A && git commit -q -m "$1"; }
pr() { git checkout -q -b "pr-$1" trunk; }
widen_report() {
    pr "$1"
    printf 'WIDTH = 100\n' > reports/summary.py
    save "widen the summary table"
}
total() {
    printf 'from billing.rates import TAX\n\n\ndef total(net):\n    return net * (1 + TAX)\n' > billing/total.py
    printf 'TAX = 0.25\n' > billing/rates.py
    printf 'from billing.total import total\n\n\ndef test_total():\n    assert total(100) == 125\n' > tests/test_total.py
}

top=$(pwd)

start 09-large-harmless-one-line-breaker
printf 'POSTCODES = {}\n' > shipping/postcodes.py
cat > shipping/cost.py <<'PY'
from shipping.postcodes import POSTCODES

FLAT = 5


def cost(postcode):
    return FLAT + POSTCODES.get(postcode, 0)
PY
printf "from shipping.cost import cost\n\n\ndef test_cost():\n    assert cost('none') == 5\n" > tests/test_cost.py
save "start"
pr 901
sed 's/FLAT = 5/FLAT = 6/' shipping/cost.py > cost.tmp && mv cost.tmp shipping/cost.py
save "change the flat rate"
pr 902
{
    echo 'POSTCODES = {'
    i=1000
    while [ $i -lt 3000 ]; do
        echo "    'P$i': $((i % 7)),"
        i=$((i + 1))
    done
    echo '}'
} > shipping/postcodes.py
save "list every postcode"
widen_report 903

start 10-large-pr-one-reachable-line
total
save "start"
pr 1001
cat > billing/rates.py <<'PY'
BANDS = (
    (50, 0.25),
    (500, 0.5),
)
BAND = 1
TAX = BANDS[BAND][1]
PY
save "split the tax by band"
pr 1002
printf 'MAX_NET = 10_000\n' >> billing/total.py
i=1000
while [ $i -lt 3000 ]; do
    echo "ROW_$i = $i"
    i=$((i + 1))
done > reports/archive.py
save "add the report archive"
widen_report 1003

start 24-deleted-module-behind-a-helper
printf "OLD = 'old'\n" > utils/legacy.py
printf 'from utils.legacy import OLD\n\n\ndef helper():\n    return OLD.upper()\n' > billing/helper.py
printf "from billing.helper import helper\n\n\ndef test_helper():\n    assert helper() == 'OLD'\n" > tests/test_helper.py
save "start"
pr 2401
git rm -q utils/legacy.py
save "remove the old labels"
pr 2402
printf "\n\nOWNER = 'billing'\n" >> billing/helper.py
save "note the helper's owner"
widen_report 2403

start 27-earlier-commit-of-the-pr
total
printf 'Billing example.\n' > README.txt
save "start"
pr 2701
printf 'TAX = 0.5\n' > billing/rates.py
save "raise the tax rate"
printf 'Billing example. Rates are in billing/rates.py.\n' > README.txt
save "say where the rates are"
widen_report 2702
pr 2703
printf "TITLE = 'Week in review'\n" > reports/names.py
save "rename the weekly report"

# 40 layers of 4 modules. Each module imports two of the next layer.
start 42-fifty-prs-deep-graph
mkdir net users
layer=1
while [ $layer -le 40 ]; do
    for k in 0 1 2 3; do
        if [ $layer -lt 40 ]; then
            next=$((layer + 1))
            cat > net/m_${layer}_$k.py <<PY
from functools import cache

from net.m_${next}_$k import value as left
from net.m_${next}_$(((k + 1) % 4)) import value as right


@cache
def value():
    return max(left(), right()) + 1
PY
        else
            printf "START = {'low': 0}\n\n\ndef value():\n    return START['low']\n" > net/m_${layer}_$k.py
        fi
    done
    layer=$((layer + 1))
done
n=1
while [ $n -le 25 ]; do
    printf "from net.m_1_0 import value\n\nUSER = $n\n" > users/u_$n.py
    n=$((n + 1))
done
printf 'from net.m_1_0 import value\n\n\ndef test_net():\n    assert value() == 39\n' > tests/test_net.py
save "start"
# Odd PRs change the net, even ones change modules that use it. 4217 is the breaker.
n=1
while [ $n -le 50 ]; do
    pr $((4200 + n))
    if [ $n -eq 17 ]; then
        printf "START = {'bottom': 0}\n\n\ndef value():\n    return START['low']\n" > net/m_40_2.py
        save "rename the low key"
    elif [ $((n % 2)) -eq 1 ]; then
        printf "\n\nNOTE = $n\n" >> net/m_$((n / 2 + 10))_$((n / 2 % 4)).py
        save "note $n in the net"
    else
        printf "from net.m_1_0 import value\n\nUSER = $((n + 100))\n" > users/u_$((n / 2)).py
        save "renumber user $((n / 2))"
    fi
    n=$((n + 1))
done
