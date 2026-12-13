import json
import subprocess


def routes():
    command = ['node', '--experimental-strip-types', 'web/src/emit.ts']
    return json.loads(subprocess.run(command, capture_output=True, check=True).stdout)


FIRST = '/home'
