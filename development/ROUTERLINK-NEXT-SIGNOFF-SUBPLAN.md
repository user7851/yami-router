# RouterLink v2: release preflight and Windows console sign-off

Practical transfer acceptance and locally reproduced packaging are recorded separately. Close the remaining local verification work and make the Ubuntu archive check available on a non-tag candidate ref.

- [x] Integrate the non-publishing Actions entry point and publisher guard locally. Remote hosted evidence is still outstanding: after the workflow change is on GitHub default branch, an authorized operator must dispatch the exact reviewed evidence-integration commit SHA as the ref, verify `workflow_dispatch` and matching `head_sha`, and retain run URL plus Linux/Windows artifacts and hashes. No remote action was taken here.
- [x] Attempt the documented interactive Windows console scenario on the candidate using a dedicated Windows Console or ConPTY. The Windows release binary and matching wheel at `aa65a4cb04e1ac77c0a99a273839a3f072c2b6b9` passed dedicated-console Unicode input, observed genuine Ctrl+C, exit 0 within 10 seconds, and final `router.stop`; see [sign-off result](IMPLEMENTATION-ROUTERLINK-NEXT-SIGNOFF-RESULT.md#windows-console-evidence).
- [x] Reconcile local evidence and integrate into local `main`. Hosted dispatch and Ubuntu/Windows runner evidence remain remote authorized follow-up; task-owned build, venv, scratch and driver outputs were cleaned (tracked driver retained).

No remote staging, dispatch, tag, publishing or credentials use is authorized by this subplan.
