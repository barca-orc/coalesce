from checks.routes import routes


def test_routes():
    assert '/orders' in routes()
