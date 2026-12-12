from shop.orders import close


def test_close():
    assert close({'id': 7}, apply=True) == {'id': 7, 'closed': True}
