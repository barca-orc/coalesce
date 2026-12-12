from pathlib import Path

ROUTES = Path(__file__).parents[2] / 'proxy' / 'routes.conf'
UPSTREAMS = {'backend'}


def test_every_route_has_a_known_upstream():
    for line in ROUTES.read_text().splitlines():
        path, upstream = line.split(' -> ')
        assert upstream in UPSTREAMS, path
