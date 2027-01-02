import collections
from collections import Counter

keys = "abac"
counts = Counter.fromkeys(keys, 0)  # xpd: counter-fromkeys
missing = Counter.fromkeys(keys)  # xpd: counter-fromkeys
qualified = collections.Counter.fromkeys(keys, 0)  # xpd: counter-fromkeys

seeded = Counter(dict.fromkeys(keys, 0))
plain = dict.fromkeys(keys, 0)
method_ref = Counter.fromkeys
args = (keys, 0)
starred = Counter.fromkeys(*args)

try:
    guarded = Counter.fromkeys(keys, 0)
except NotImplementedError:
    guarded = Counter(dict.fromkeys(keys, 0))
