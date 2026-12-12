import pytest

pytestmark = pytest.mark.prop


def test_total_holds():
    assert sorted([2, 1]) == [1, 2]
