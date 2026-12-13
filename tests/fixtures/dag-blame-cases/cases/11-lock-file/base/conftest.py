# Stands for the installer: puts the locked version of each package on the path.
import sys
from pathlib import Path

ROOT = Path(__file__).parent
for line in (ROOT / 'requirements.lock').read_text().split():
    sys.path.insert(0, str(ROOT / 'vendor' / line.replace('==', '-')))
