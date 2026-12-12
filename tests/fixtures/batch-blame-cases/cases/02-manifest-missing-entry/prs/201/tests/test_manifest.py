import json
from pathlib import Path

HERE = Path(__file__).parent


def test_every_test_file_is_listed():
    listed = set(json.loads((HERE / 'durations.json').read_text()))
    found = {f'tests/{path.name}' for path in HERE.glob('test_*.py')}
    assert found <= listed, sorted(found - listed)
