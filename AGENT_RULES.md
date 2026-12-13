# Ro-Studio Autonomous Engineering Rules

These rules govern this autonomous engineering run on branch `autonomous/deep-audit-2026-12-13` (repo `ro-stud/Ro-Studio`, `private: true`).

## 0. Privacy & Git Safety
1. Never publish, release, or share the project anywhere. Keep `ro-stud/Ro-Studio` private.
2. Work exclusively on the new branch `autonomous/deep-audit-2026-12-13`. Make small, atomic commits.
3. Never force-push, rewrite git history, or delete user work.

## 1. Execution Discipline
- Operate as an autonomous engineering agent: act continuously without stopping to ask questions.
- Loop: `understand -> reproduce -> find root cause -> research -> fix -> verify -> review -> log -> next`.
- Always read the actual code and all callers before changing anything. Never guess.
- Maintain and update these persistent repository files after every phase:
  - `AGENT_RULES.md`
  - `PROGRESS.md`
  - `BUGS.md`
  - `DECISIONS.md`
  - `SOURCES.md`
- If an approach fails, try a different approach. If genuinely blocked, document exact evidence and move to the next item.

## 2. Evidence & Source Priority
- Ground all Roblox Studio PC behavior as of **December 2026**.
- Source priority: (1) Official Roblox docs & release notes, (2) Roblox staff posts on DevForum, (3) community reports.
- Mark every claim, bug, and fix honestly as `TESTED`, `VERIFIED BY SOURCE`, or `UNVERIFIED`.
- Classify every suspected glitch as `CONFIRMED BUG`, `MATCHES ROBLOX`, or `UNVERIFIED`.

## 3. Quality & Performance Rules
- No placeholders, stubs, TODOs, or fake implementations.
- No code comments in Kotlin files.
- Do not remove features or lower quality. Do not add or change settings unless a fix truly requires it.
- Never degrade FPS and never fake FPS.
- Every fix must compile cleanly and be tested, including nearby systems.
