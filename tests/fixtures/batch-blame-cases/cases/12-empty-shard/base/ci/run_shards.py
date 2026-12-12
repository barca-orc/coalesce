"""The unit job: split the test files into two shards and run each without the property tests."""
import math
import subprocess
import sys
from pathlib import Path

SHARDS = 2
files = sorted(str(path) for path in Path('tests').glob('test_*.py'))
size = math.ceil(len(files) / SHARDS)
failed = False
for shard in range(SHARDS):
    chunk = files[shard * size : (shard + 1) * size]
    code = subprocess.run([sys.executable, '-m', 'pytest', '-q', '-m', 'not prop', '-p', 'no:cacheprovider', *chunk]).returncode if chunk else 5
    if code != 0:
        failed = True
        print(f'FAILED shard-{shard + 1} (pytest exit {code})')
sys.exit(1 if failed else 0)
