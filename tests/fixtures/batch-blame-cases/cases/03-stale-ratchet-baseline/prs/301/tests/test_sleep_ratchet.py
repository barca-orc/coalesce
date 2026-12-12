import json
from pathlib import Path

HERE = Path(__file__).parent
NEEDLE = 'time.' + 'sleep('


def test_no_new_sleeps():
    baseline = json.loads((HERE / 'sleep_baseline.json').read_text())
    counts = {f'tests/{path.name}': path.read_text().count(NEEDLE) for path in HERE.glob('test_*.py')}
    assert {name: n for name, n in counts.items() if n} == baseline
