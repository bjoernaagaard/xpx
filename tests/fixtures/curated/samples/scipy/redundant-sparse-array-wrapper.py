"""A formatted Kronecker product with a sparse array already returns an array."""

from scipy.sparse import csr_array, eye_array, kron

block = csr_array([[1, -1], [-1, 1]])
blocks = csr_array(  # xpd: redundant-sparse-array-wrapper
    kron(eye_array(3), block, format="csr"),
)
