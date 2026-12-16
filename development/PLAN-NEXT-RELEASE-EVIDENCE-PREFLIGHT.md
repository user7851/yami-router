# Module: prepare exact-revision release evidence and CI preflight

Read `PLAN-NEXT-RELEASE-VERIFICATION.md`, the migration gate and audit, and the candidate workflows and release instructions. This is preparation while local release blockers are being investigated. It does not need a build slot or network writes.

- [x] Map each release criterion to its actual command/workflow, artifact/evidence and existing exact-SHA coverage. Flag which commands are historical, unavailable or stale at `15a84c4575d875689d16c29ed36b3d418559350b`. Include both platforms, default qualification, live F and interruption evidence, wheel/archive provenance and installed-package/launcher coverage. Completed as an evidence audit; the candidate is not certified.
- [x] Inspect current CI workflow triggers and pinning, and document viable exact-SHA staging routes and prerequisites without dispatching, pushing, tagging or assuming access. Clarify the validation required before any move of `main` and the split between release sign-off and publication.
- [x] Provide a concrete evidence manifest/template with exact commands and pass/fail decision boundaries in `RESULT-NEXT-RELEASE-EVIDENCE-PREFLIGHT.md`; mark completed steps here. Do not certify the candidate or perform heavy runs. Preserve existing files; no remote writes.

Result: [RESULT-NEXT-RELEASE-EVIDENCE-PREFLIGHT.md](RESULT-NEXT-RELEASE-EVIDENCE-PREFLIGHT.md). The audit was performed at the exact candidate SHA and did not run builds, dispatch CI, push, tag, publish, or edit source.
