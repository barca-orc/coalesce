import json
from pathlib import Path

import pytest

LIMITS = json.loads((Path(__file__).parent.parent / "tidepool/limits.json").read_text())


@pytest.mark.parametrize("water", ["fresh", "brackish", "salt"])
def test_low_is_below_high(water):
    assert LIMITS[water]["low"] < LIMITS[water]["high"]
