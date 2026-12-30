import numpy as np
from numpy import identity as basis

edge = np.eye(cuts.shape[1])[-1]  # xpd: dense-identity-row
start = np.eye(len(powers))[0]  # xpd: dense-identity-row
row = np.eye(steps + 1, dtype=np.float32)[+3]  # xpd: dense-identity-row
last = basis(n)[-1]  # xpd: dense-identity-row

small = np.eye(4)[0]
column = np.eye(n)[:, 0]
