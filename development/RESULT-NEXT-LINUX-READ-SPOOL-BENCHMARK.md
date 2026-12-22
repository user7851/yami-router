# Linux ReadSpool matched benchmark

Status: complete. The pinned baseline/variant pair ran on Linux with the requested 1 MiB P0 and shared RWP/L cells. The diagnostic variant completed the retry with zero operation failures, but its shared RWP/L RSS growth exceeded the existing 256 MiB budget; this is benchmark evidence, not a cutover authorization.

## Provenance

- Base source: `15a84c4575d875689d16c29ed36b3d418559350b`; archive SHA-256 `6D793A12638684A03124E6D91C16E5DD5C4C2601E3C468F13C01A747299B2EDB`.
- Variant source: `17b4526d97d17116abfeb284ae5a04d5a16318be`; archive SHA-256 `EFD64C41F1AF3F5614BE58ACCFDCD485E4EE02CF25CC3C09CB86D5A0E0D6DBCA`.
- Linux baseline ELF SHA-256: `F01555FCC597D7AE63C3B90C36D3C90F3F10650551F641747BCBBD4EBF98F3B9`.
- Linux variant ELF SHA-256: `46B2F0E25523AC470475445328FC7D005F2C53DEC4CC872B34D4FFF483AB7D8A`.
- Shared pure-Python wheel, built from the exact base source with a deterministic stdlib builder: `3DCA85BDA16F479FC2C26BEF76E5F68E09B3333350918D872C7481FA6FDCC18C`.
- Runtime: Python 3.14.10, `grpcio 1.81.1`, `protobuf 6.33.5`, `typing-extensions 4.16.0`; Linux 6.18.66, x86_64, 4 logical CPUs. Loader verification used the VM's documented `libstdc++.so.6` path.
- Corpus archive SHA-256: `2E4F6295C91A5B80C52465B25D57BB71834F9D8F962B50497BB8B1E5CABEB65F`; corpus manifest SHA-256: `DF73674C4EB1D020C666D8D16D2DC4CAA1857B4B3FF02D30A3C1166437204615`.
- Raw result archive: `E:/yami-side-work/read-spool-benchmark-inputs/rsp-read-spool-results.tar.gz`; SHA-256 `E31314F4BB5F25217CDEFF836C20636AB809FFC56D795561B4662959B680A677`.

All Linux actions used `vmssh`. Candidate source and hunks were not modified and no push was performed.

## Configuration and execution

Each arm used server `result_part_bytes=1048576` and client `--part-bytes 1048576`, seed 42, UDS transport, no compression, the existing 3,000-operation timed window and 1,000-operation warmup. Cells were P0/S (`#104`, separate) and shared RWP/L (`#186`, shared), run with the same corpus, runtime, scheduler seed, and benchmark driver. The first variant shared cell failed during measured work after disconnects; its raw directory was retained. The one allowed retry completed successfully for all four cells and is the scored result below.

## Successful retry results

| Arm/cell | Completed operations | Errors/losses | Delivery p99 | Router RSS idle → peak | Max frame |
| --- | ---: | ---: | ---: | ---: | ---: |
| baseline P0/S #104 | 6000 / 6000 | 0 | 4.686 ms | 98.05 → 98.09 MiB | n/a |
| baseline shared RWP/L #186 | 6078 / 6078 | 0 | 650.441 ms | 97.00 → 577.10 MiB | 1,048,589 B |
| variant P0/S #104 | 6000 / 6000 | 0 | 4.540 ms | 93.64 → 93.68 MiB | n/a |
| variant shared RWP/L #186 | 6082 / 6082 | 0 | 872.268 ms | 92.78 → 606.95 MiB | 1,048,589 B |

The operation count includes the driver's read/write/publication operation rows; the shared rows include the expected 3,000 publication deliveries and all state operations. Every scored operation was `ok`, and every router exited cleanly with a recorded `router.stop`.

The initial variant shared attempt is not scored: it completed warmup, then recorded 1,292 successful publication ACKs, 1,359 successful deliveries, 102 lost ACKs, 35 delivery timeouts, and subsequent disconnects, with a roughly 546 MiB router RSS peak. The retry is the valid completed result.

## Interpretation and cleanup

The 1 MiB frame target matched on both shared arms: maximum observed envelope frame size was 1,048,589 bytes. Both shared runs exceeded the existing 256 MiB sampled router-RSS growth budget: baseline growth was approximately 480.10 MiB and variant growth approximately 514.17 MiB. The variant also had higher shared delivery p99 than this baseline retry (872.268 ms versus 650.441 ms). These are valid matched observations, but no causal effect claim is made from this single paired run and no release/cutover decision follows.

The retained raw archive contains the four retry directories plus the failed first variant attempt. After collection, VM task-owned benchmark source, virtualenv, staging, runtime wheels, Rust target/cache paths, and temporary archives were removed. Final VM free space was 7.3 GiB. Candidate status remains otherwise untouched.
