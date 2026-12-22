# RouterLink Next — target reconciliation

**Status:** assigned; target decision pending.

## Scope

- Compare the embedded Router/Core at `8b2a9f0` with the standalone-only baseline `6c24038`, using the historical migration plan at `8b2a9f0` and the current standalone plan. Record both normative entry points and which evidence actually transfers.
- Identify the smallest safe starting point and integration boundaries if the embedded profile is selected. Identify the first actionable acceptance slice if standalone is selected. Reuse existing history and reports; leave historical files intact.
- Check which branch and archived checkpoints are available locally. Distinguish any unknown from an actual blocker. Do not restore product files, change contracts, run builds or tests, or claim acceptance while the target decision is pending.
- Record findings, proposed ownership, decisions, and completion in this subplan. Integrate only this document into local `main` after confirming that no unexpected workspace changes are staged.
