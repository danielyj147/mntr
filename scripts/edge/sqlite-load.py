import sqlite3, sys

path, mode = sys.argv[1:3]
db = sqlite3.connect(path)
db.execute(f"PRAGMA journal_mode={mode}")
db.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, body TEXT)")
for batch in range(20):
    with db:
        db.executemany("INSERT INTO items (body) VALUES (?)", [(f"row {batch}-{i} " * 8,) for i in range(500)])
    with db:
        db.execute("DELETE FROM items WHERE id % 7 = ?", (batch % 7,))
db.execute("VACUUM")
result = db.execute("PRAGMA integrity_check").fetchone()[0]
count = db.execute("SELECT count(*) FROM items").fetchone()[0]
db.close()
again = sqlite3.connect(path)
reread = again.execute("SELECT count(*) FROM items").fetchone()[0]
print(result, count, reread)
sys.exit(0 if result == "ok" and count == reread and count > 0 else 1)
