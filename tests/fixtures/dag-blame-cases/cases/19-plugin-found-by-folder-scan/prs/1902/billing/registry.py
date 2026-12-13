import pkgutil
from importlib import import_module
from pathlib import Path

FOLDER = Path(__file__).parent.parent / 'plugins'


def load():
    found = {}
    for item in pkgutil.iter_modules([str(FOLDER)]):
        module = import_module('plugins.' + item.name)
        found[module.KIND] = module.run
    return found


NAME = 'plugins'
