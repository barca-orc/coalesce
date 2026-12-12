import time

from shop.shipping import cost


def test_cost():
    time.sleep(0)
    assert cost(1) == 5.0
    assert cost(3) == 9.0
