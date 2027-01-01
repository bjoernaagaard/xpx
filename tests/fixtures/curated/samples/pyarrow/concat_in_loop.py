import pyarrow as pa
from pyarrow import concat_arrays as join

out = seed
for part in tables:
    out = pa.concat_tables([out, part])  # xpd: concat-in-loop

values = initial
for batch in batches:
    values = join((values, batch))  # xpd: concat-in-loop

# Clean usage
combined = pa.concat_tables([seed, *tables])

for part in tables:
    out = pa.concat_tables([seed, part])

for part in tables:
    out = pa.concat_tables([part, out])

for part in tables:
    out = pa.concat_tables([out, part], promote_options="default")

for part in tables:
    out = pa.concat_tables([out, part])
    emit(out)
