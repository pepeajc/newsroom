# Ollama notes

- **`num_ctx` must be explicit.** Without it Ollama uses a small default context and silently truncates
  long prompts (no error). Set per request from `config/global.toml [ollama].num_ctx`.
- Use `format` with a JSON Schema for structured outputs (editor, facts, verifier).
- Group calls by model and use `keep_alive` to avoid reload cost; on this laptop a 14B load takes noticeable time.
- GPU: Quadro P1000 4 GB → a 3–4B model fits fully; 14B is partially offloaded. Check with `ollama ps`.
- After a driver update, `nvidia-smi` may fail with "Driver/library version mismatch" until reboot;
  Ollama then silently falls back to CPU. If a reboot does not fix it, compare
  `cat /proc/driver/nvidia/version` (kernel module) with `nvidia-smi`'s NVML version: Ubuntu's prebuilt
  `linux-modules-nvidia-580-<kernel>` can lag behind `nvidia-driver-580`. Fix = boot a kernel whose module
  matches (`modinfo -k <kernel> nvidia | grep ^version`). Avoid DKMS/.run (Secure Boot is on).
  2026-12-05 root cause was the `main` component missing from `/etc/apt/sources.list.d/ubuntu.sources`
  (kernel frozen at 6.14.0-33); restored, now kernel 7.0.0-44 + driver 580.196.07.
- P1000 is Pascal (compute 6.1). Ollama 0.40's `cuda_v13` libs skip it ("compute capability not in compiled
  architectures"), but the `cuda_v12` libs pick it up. Check the log line `inference compute ... library=CUDA`
  (`journalctl -u ollama -b | grep 'inference compute'`). If a future Ollama drops cuda_v12, the GPU is lost.
- **`/api/ps` / `ollama ps` under-reports gemma4 models** (llamacpp runner): gemma4:12b showed `710 MB, 100% GPU`
  while `nvidia-smi` showed 3.6 GB VRAM used and the `llama-server` RSS was ~8.4 GB. For gemma4 measure with
  `nvidia-smi` + process RSS. qwen3 / qwen3.5 values look plausible.
- **Client HTTP timeout must exceed the worst-case generation.** qwen3:14b runs ~1.7 tok/s here (79% CPU);
  a 3500-token fact sheet does not finish in 30 min. Ollama logs the aborted request as `500 | 30m0s`.

## Registry downloads time out → pull from Hugging Face
On this network `ollama pull <library model>` fails with `dial tcp …r2.cloudflarestorage.com:443: i/o timeout`
(ollama.com itself answers). Hugging Face works. The facts/writer model is installed with:
```
ollama pull hf.co/unsloth/gemma-4-26B-A4B-it-GGUF:UD-Q4_K_M
ollama cp hf.co/unsloth/gemma-4-26B-A4B-it-GGUF:UD-Q4_K_M gemma4-26b-a4b:q4km   # name used in config
```
Ollama loads it with 0/31 layers on the GPU (CPU only, ~5.5 tok/s); weights are mmapped, so RAM shows as cache.
