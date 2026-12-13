import subprocess


def tier(value):
    subprocess.run(['rustc', 'crates/tier/src/main.rs', '-o', 'tier-bin'], check=True)
    return subprocess.run(['./tier-bin', str(value)], capture_output=True, check=True, text=True).stdout.strip()


DEFAULT = 'basic'
