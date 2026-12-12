# Architectural & Engineering Decisions (`autonomous/deep-audit-2026-12-13`)

| Date | Decision | Rationale |
|---|---|---|
| 2026-12-13 | Created dedicated branch `autonomous/deep-audit-2026-12-13` off `main` (`3b9a61b`). | Isolates all autonomous fixes, harness docs, and tests cleanly without touching `main` or rewriting history. |
| 2026-12-13 | Store 10 parallel research reports in workspace scratch directory while recording verified findings and citations in tracked `SOURCES.md`, `BUGS.md`, and `FEATURES.md`. | Keeps repository clean and focused on durable engineering docs while preserving full raw reports for Orchestrator A (Builder) and Orchestrator B (Skeptic). |
