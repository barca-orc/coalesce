from shop.shipping import cost


def test_cost():
    assert cost(1) == 5.0
    assert cost(3) == 9.0
