def close(order, *, apply):
    return {'id': order['id'], 'closed': apply}
