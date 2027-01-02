import gzip
import tempfile

with tempfile.TemporaryFile() as tmp:
    tmp.write(gzip.compress(b"hello"))
    tmp.seek(0)
    with gzip.GzipFile(fileobj=tmp) as source:  # xpd: gzip-fileobj-without-mode
        print(source.read())

with open("output.gz", "wb") as raw:
    with gzip.GzipFile(fileobj=raw) as out:  # xpd: gzip-fileobj-without-mode
        out.write(b"hello")

with tempfile.NamedTemporaryFile() as archive:
    with gzip.GzipFile(fileobj=archive, mode="wb") as writer:
        writer.write(b"hello")
