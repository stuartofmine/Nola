# Third-party notices

Nola contains code from the projects below. Each part keeps its own license. Libraries that are only downloaded during a build (Cargo, npm, Gradle, Swift packages, Go modules) are listed in their lock files and keep their own licenses too.

## OpenAI Codex

Source: https://github.com/openai/codex

```text
OpenAI Codex
Copyright 2025 OpenAI
```

Licensed under the Apache License, Version 2.0 (see [Apache-2.0.txt](Apache-2.0.txt)).

These parts are derived from Codex and have been modified for Nola:

- `crates/nola-tools/src/file_pipeline.rs`: parsing, matching and applying the structured patch format (`*** Begin Patch`).
- `crates/nola-engine/src/policy.rs`: detecting dangerous shell commands.

## a2ui-svelte

Source: https://github.com/ChaliceForAuri/a2ui-svelte, Apache License, Version 2.0.
Modified for Nola in `apps/web/frontend/src/vendor/a2ui-svelte`; see `LICENSE` and `ADAPTATION.md` there.

## tiny_http

Source: https://github.com/tiny-http/tiny-http, MIT or Apache License, Version 2.0.
Modified for Nola in `vendor/tiny_http`; see `LICENSE-MIT` and `LICENSE-APACHE` there.

## nature-skills

Source: https://github.com/Yuan1z0825/nature-skills, Apache License, Version 2.0.
Adapted in `apps/macos/Resources/NolaBuiltInSkills.bundle`; see `nature-shared/LICENSE` and `nature-shared/NOTICE.txt` there.

## Mermaid

Source: https://github.com/mermaid-js/mermaid, MIT License, Copyright (c) 2014 - 2022 Knut Sveidqvist.
Shipped as `mermaid.min.js`. The file carries the notices of the libraries inside it.

## Fonts

Inter and JetBrains Mono, SIL Open Font License 1.1. See `apps/web/frontend/public/font-licenses`.

## Tailcat

Source: https://github.com/tailscale/tailcat, BSD 3-Clause License. See `transport/tailcat/THIRD_PARTY_NOTICES.md`.
