from areas.centre import centre
from areas.east import east
from areas.north import north
from areas.south import south
from areas.west import west


def row():
    return [north(), south(), east(), west(), centre()]
