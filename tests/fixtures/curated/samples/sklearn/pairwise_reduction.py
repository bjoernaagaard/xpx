from sklearn.metrics import pairwise_distances as dist
from sklearn.metrics.pairwise import euclidean_distances as euclid

idx = dist(X, Y).argmin(axis=1)  # xpd: pairwise-distance-reduction
nearest = dist(X, Y, metric="euclidean").argmin(0)  # xpd: pairwise-distance-reduction
values = euclid(X, Y).min(axis=0)  # xpd: pairwise-distance-reduction
dist(X, None).min(1)
dist(X, Y).min()
euclid(X, Y, squared=True).min(0)
