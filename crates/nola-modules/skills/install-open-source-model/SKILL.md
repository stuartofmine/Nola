---
name: install-open-source-model
description: Choose, download, start and test an open-source model that fits this computer. Use when the user names a model or a repository, or asks which model the computer can run.
---

# Install an open-source model

Turn a model name into one local model that really answers. A finished download is not yet a usable model.

All steps go through `local_model_manage`. If it is not in your tool list, find it with `tool_search`. Never download or install with your own script.

## Workflow

1. `hardware` shows the accelerator, memory and disk. `engine_status` with `engine` (`llama.cpp`, `mlx`, `vllm` or `ollama`) shows whether that engine is installed.
2. Keep the model that the user named. `search_hub` with `query` and `engine` finds its published files. Without a named model, `recommend` lists models that fit this computer.
3. Choose the file. Prefer MLX on Apple silicon and GGUF elsewhere. The file, the context and some headroom must fit into the memory of the accelerator. Prefer the publisher of the model, then a well-known converter. If nothing fits, say so instead of lowering the context in silence.
4. Show repository, file, size, quantization, licence and the trade-off. Ask before the download, unless the user has already asked for exactly this.
5. `download_start` with `url`, `dest_path`, `name`, `engine`, `quantization` and, where published, `sha256`. It runs in the background and resumes after an interruption. Report progress from `download_status` when the user asks. Do not wait for it in the turn.
6. If the engine is missing, `setup` explains how to get it. Use `opt_in_install` only when the user agreed.
7. `start` with the `id` or `model_path` and a free `port`, then `probe` its `endpoint`. Ask the model one short question to see that it answers.

## User control

- Never accept the terms of a gated model, overwrite or delete another model, or run code from a repository without a clear yes.
- Stop a model that was started only for the test, with `stop`.

## Report

Name the model, file, quantization, context, size and endpoint. Say whether it is downloaded, started, or has answered. Label estimates as estimates.
