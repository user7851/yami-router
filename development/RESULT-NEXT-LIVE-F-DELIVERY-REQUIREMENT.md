# Live F same-Connect delivery requirement

Status: complete in the candidate tooling only.

`development/tooling/check_next_transfer_gate.py` now accepts either read
observation order between the same-Connect `Delivery` and final `ResultPart`.
It continues to require both frames from the correct sources: Delivery has
request ID `0`, the owner, the active generation, and the exact publication;
ResultPart frames have the read request ID, contiguous indexes, non-empty data,
and a final marker. The held snapshot is still checked as hash B and the new
read as hash A. Upload pause/resume, abort/commit, delivery progress/deadlines,
snapshot, frame-size, hash, and explicitly diagnostic held-order checks were not
changed.

Verification:

- `py -3.14 -m py_compile development/tooling/check_next_transfer_gate.py`
- `PYTHONPATH=python py -3.14 -B -m pytest -q -p no:cacheprovider development/tooling/test_check_next_transfer_gate.py`
  (6 passed, including a regression test for both observation orders)

No Rust build, cache creation, push, or production change was performed.
