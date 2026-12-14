"""Reads one value from the sensor daemon that the CI job starts."""

import socket


def read(channel):
    with socket.create_connection(("127.0.0.1", 4410), timeout=5) as link:
        link.sendall(channel.encode())
        return int(link.recv(16))
