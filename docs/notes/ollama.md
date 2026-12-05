# Ollama notes

- **`num_ctx` must be explicit.** Without it Ollama uses a small default context and silently truncates
  long prompts (no error). Set per request from `config/global.toml [ollama].num_ctx`.
- Use `format` with a JSON Schema for structured outputs (editor, facts, verifier).
- Group calls by model and use `keep_alive` to avoid reload cost; on this laptop a 14B load takes noticeable time.
- GPU: Quadro P1000 4 GB → a 3–4B model fits fully; 14B is partially offloaded. Check with `ollama ps`.
- After a driver update, `nvidia-smi` may fail with "Driver/library version mismatch" until reboot;
  Ollama then silently falls back to CPU.
