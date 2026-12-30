import tempfile
from tempfile import TemporaryDirectory
from pathlib import Path

path = tempfile.TemporaryDirectory().name  # xpd: temporary-directory-discarded-owner
other = Path(TemporaryDirectory(prefix="job-", delete=True).name)  # xpd: temporary-directory-discarded-owner
owner = TemporaryDirectory()
kept = owner.name
retained = TemporaryDirectory(delete=False).name
with TemporaryDirectory() as directory:
    print(directory)
