from shipping.cost import cost


def test_cost():
    assert cost(5) == 8
