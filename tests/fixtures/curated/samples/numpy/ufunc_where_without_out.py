import numpy as np
from numpy import log as ln

root = np.sqrt(values, where=mask)  # xpd: ufunc-where-without-out
ratio = np.divide(total, size, where=size > 0)  # xpd: ufunc-where-without-out
logged = ln(values, where=False)  # xpd: ufunc-where-without-out
unmasked = np.sqrt(values, where=True)
explicit = np.sqrt(values, where=mask, out=None)
buffered = np.sqrt(values, buffer, where=mask)
reduced = np.add.reduce(values, where=mask)
