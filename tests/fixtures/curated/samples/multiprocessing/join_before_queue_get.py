import multiprocessing as mp


def send(q, n):
    q.put(list(range(n)))


if __name__ == "__main__":
    q = mp.Queue()
    p = mp.Process(target=send, args=(q, 50000))
    p.start()
    p.join()  # xpd: join-before-queue-get
    result = q.get()

    other = mp.Queue()
    child = mp.Process(target=send, args=(other, 50000))
    child.start()
    received = other.get()
    child.join()
