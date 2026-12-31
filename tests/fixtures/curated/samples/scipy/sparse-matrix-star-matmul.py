"""Legacy SciPy sparse matrix multiplication written with * instead of @.

A line that xpd reports ends with a comment that names the rule.
"""

from scipy import sparse

matrix = sparse.random(8, 8, 0.3).tocsr()  # xpd: sparse-matrix-api
product = matrix * matrix  # xpd: sparse-matrix-star-matmul

array = sparse.random_array((8, 8), density=0.3).tocsr()
elementwise = array * array
explicit = matrix @ matrix
scaled = 2.0 * matrix
