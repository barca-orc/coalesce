import pytest

pytestmark = pytest.mark.prop


def test_order_holds():
    assert sorted([2, 1]) == [1, 2]
