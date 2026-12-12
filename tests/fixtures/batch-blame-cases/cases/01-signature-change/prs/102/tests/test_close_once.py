from shop.orders import close


def _close(**changes):
    return close({'id': 1}, apply=True, **changes)


def test_closed_once():
    assert _close()['closed'] is True
