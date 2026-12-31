import multiprocessing as mp
from multiprocessing.pool import ThreadPool


with mp.Pool(2) as pool:  # xpd: pool-without-main-guard
    result = pool.map(abs, [-1, 2])


with ThreadPool(2) as threads:
    threads.map(abs, [-1, 2])


with mp.get_context("fork").Pool(2) as fork_pool:
    fork_pool.map(abs, [-1, 2])


def main():
    with mp.Pool(2) as local_pool:
        return local_pool.map(abs, [-1, 2])


if __name__ == "__main__":
    with mp.Pool(2) as guarded:
        print(guarded.map(abs, [-1, 2]))

    ctx = mp.get_context("spawn")
    with ctx.Pool(2) as spawn_pool:
        print(spawn_pool.map(abs, [-1, 2]))


if "__main__" == __name__:
    if True:
        with mp.Pool(2) as nested:
            print(nested.map(abs, [-1, 2]))
