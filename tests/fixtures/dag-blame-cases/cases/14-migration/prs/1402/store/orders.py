from store.db import connect


def add(total):
    db = connect()
    db.execute('insert into orders (total) values (?)', (total,))
    return db.execute('select total from orders').fetchone()[0]


TABLE = 'orders'
