import multiprocessing as mp


def start_workers():
    return 2


if __name__ == "__main__":
    workers = start_workers()
    pool = mp.Pool(processes=workers)  # xpd: unused-pool
