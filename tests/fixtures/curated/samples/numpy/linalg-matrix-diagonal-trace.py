import numpy as np


def matrices():
    x = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    diagonal = np.diagonal(x, axis1=-2, axis2=-1)  # xpd: linalg-matrix-diagonal-trace
    y = np.asarray([[[1, 2], [3, 4]]], dtype=np.float64)
    trace = np.trace(y, offset=1, axis1=-2, axis2=-1)  # xpd: linalg-matrix-diagonal-trace
    return diagonal, trace


def correlation_scale(covariance):
    mats = np.asarray(covariance, dtype=np.float64)
    scale = np.sqrt(np.diagonal(mats, axis1=-2, axis2=-1))  # xpd: linalg-matrix-diagonal-trace
    return scale


def explicit_zero_offset(data):
    arr = np.asarray(data, dtype=np.float64)
    return np.trace(arr, axis2=-1, offset=0, axis1=-2)  # xpd: linalg-matrix-diagonal-trace


def already_matrix_api(data):
    x = np.asarray(data, dtype=np.float64)
    return np.linalg.diagonal(x), np.linalg.trace(x, offset=1)


def negatives(data, offset_k, out_buf):
    a = np.asarray(data, dtype=np.float64)
    swapped = np.diagonal(a, axis1=-1, axis2=-2)
    b = np.asarray(data, dtype=np.float64)
    pos_axes = np.diagonal(b, axis1=1, axis2=2)
    c = np.asarray(data, dtype=np.float64)
    pos_offset = np.diagonal(c, 1, axis1=-2, axis2=-1)
    d = np.asarray(data, dtype=np.float64)
    with_out = np.trace(d, axis1=-2, axis2=-1, out=out_buf)
    e = np.asarray(data, dtype=np.float64)
    with_dtype = np.trace(e, axis1=-2, axis2=-1, dtype=np.float64)
    f = np.asarray(data, dtype=np.float64)
    var_offset = np.trace(f, offset=offset_k, axis1=-2, axis2=-1)
    g = np.asarray(data, dtype=np.float64)
    method_call = g.trace(axis1=-2, axis2=-1)
    h = np.asarray(data, dtype=float)
    builtin_float = np.diagonal(h, axis1=-2, axis2=-1)
    i = np.asarray(data, dtype=np.float64)
    i[0] = 0.0
    after_mutation = np.diagonal(i, axis1=-2, axis2=-1)
    return (
        swapped,
        pos_axes,
        pos_offset,
        with_out,
        with_dtype,
        var_offset,
        method_call,
        builtin_float,
        after_mutation,
    )
