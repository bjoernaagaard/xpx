from multiprocessing import Pool


if __name__ == "__main__":
    workers = 2
    pool = Pool(processes=workers)  # xpd: unmanaged-pool
    values = [-1, 2]
    result = pool.map(abs, values)
    print(result)

    with Pool(workers) as managed:
        print(managed.map(abs, values))
