---
name: implement-code
description: Implement a requested change in an existing codebase. Use for features and fixes that change files; do not use for a review without changes.
---

# Code implementation

Make the smallest coherent change that delivers what was asked, all the way to where the user sees it.

## Workflow

1. Read the instructions of the repository and the code that the change touches, with its callers. Check assumptions against current documentation and the running program.
2. Keep each rule in one authoritative place. Extend what exists instead of adding a second version of it.
3. Change the callers together with the contract. Keep saved data and published interfaces compatible.
4. Handle failure honestly: an error must reach the user, and an interrupted write must not leave half a state.
5. Run the checks of the project, and try the behaviour itself. Read the current state again before you repeat a write.

## User control

- Ask before you install dependencies, change credentials, delete the user's work, or leave the approved workspace.
- Keep the user's drafts and unrelated changes as they are.
- If a tool or a permission is missing, name it and say how to go on. Keep the finished part.

## Report

Say what changed, how it was verified, and what was not verified. Compilation alone is no proof of behaviour.
