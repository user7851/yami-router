# RouterLink v2: release preflight and Windows console sign-off

Practical transfer acceptance and locally reproduced packaging are recorded separately. Close the remaining local verification work and make the Ubuntu archive check available on a non-tag candidate ref.

- [ ] Provide a non-publishing Actions entry point for the same Ubuntu/Windows release build, archive and installed-wheel smoke jobs used for tags. Guard the publisher explicitly. Keep the change narrow, validate the workflows and document how an authorized operator checks out and verifies the exact candidate SHA.
- [ ] Attempt the documented interactive Windows console scenario on the candidate using a dedicated Windows Console or ConPTY. Reuse a driver if accessible, otherwise use a task-local minimal probe. Verify Unicode input, a genuine Ctrl+C event, an exit within the documented deadline and `router.stop`. Record the concrete blocker if the system supports only pipes.
- [ ] Reconcile the local evidence with the integrated source and record the remaining authorized runner actions. Integrate any changes and the result into local `main`; clean the task-owned worktree, branch, Rust build cache and scratch.

No remote staging, dispatch, tag, publishing or credentials use is authorized by this subplan.
