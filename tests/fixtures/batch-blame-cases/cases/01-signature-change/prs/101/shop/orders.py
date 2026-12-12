def close(order, *, apply, listed):
    return {'id': order['id'], 'closed': apply, 'listed': listed}
