import sqlite3
from sqlite3 import connect

sqlite3.connect("database.db", 2.5)  # xpd: sqlite-connect-keyword-arguments
connect("database.db", delay, factory=custom)  # xpd: sqlite-connect-keyword-arguments
sqlite3.connect("database.db", timeout=2.5)
sqlite3.connect("database.db", *options)
