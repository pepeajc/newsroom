#!/usr/bin/env python3
"""Phase 0 model benchmark (dev tool, stdlib only). See docs/notes/benchmarks.md.

Inputs : data/bench/a*.txt + data/bench/meta.json (real articles, git-ignored).
Outputs: data/bench/results/<stage>/<model>/<article>.json  (raw output + metrics).

  python3 scripts/bench/bench.py editor   --models qwen3.5:4b gemma4:e4b
  python3 scripts/bench/bench.py facts    --models qwen3.5:9b gemma4:12b qwen3:14b
  python3 scripts/bench/bench.py writer   --models ... [--sheets-from <facts model>]
  python3 scripts/bench/bench.py verifier --models ...
  python3 scripts/bench/bench.py summary

Each stage runs model by model (grouped, like the real pipeline) and unloads the model afterwards.
"""
import argparse, json, os, re, subprocess, sys, time, tomllib, unicodedata, urllib.error, urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BENCH = ROOT / "data" / "bench"
RES = BENCH / "results"
GLOBAL = tomllib.loads((ROOT / "config/global.toml").read_text())
OLLAMA = GLOBAL["ollama"]["url"]
NUM_CTX = GLOBAL["ollama"]["num_ctx"]
AREA = tomllib.loads((ROOT / "config/areas/nba/area.toml").read_text())
WRITER_FOR = {"records": "analyst", "injuries": "recap", "games": "recap", "trades": "market"}

# ---------------------------------------------------------------- ollama

def post(path, body, timeout=1800):
    req = urllib.request.Request(OLLAMA + path, json.dumps(body).encode(), {"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        return json.loads(r.read())


def chat(model, system, user, schema=None, temperature=0.1, max_tokens=2048):
    body = {"model": model, "stream": False, "think": False, "keep_alive": GLOBAL["ollama"]["keep_alive"],
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}],
            "options": {"temperature": temperature, "num_ctx": NUM_CTX, "num_predict": max_tokens}}
    if schema:
        body["format"] = schema
    t0 = time.time()
    try:
        r = post("/api/chat", body)
    except urllib.error.HTTPError as e:  # model without thinking support rejects "think"
        if "think" not in e.read().decode(errors="replace"):
            raise
        body.pop("think")
        r = post("/api/chat", body)
    ps = json.loads(urllib.request.urlopen(OLLAMA + "/api/ps").read())
    loaded = next((m for m in ps.get("models", []) if m["name"] == model or m["model"] == model), {})
    ns = 1e9
    perf = {
        "done_reason": r.get("done_reason"),
        "wall_s": round(time.time() - t0, 1),
        "load_s": round(r.get("load_duration", 0) / ns, 1),
        "prompt_tokens": r.get("prompt_eval_count", 0),
        "prompt_tok_s": round(r.get("prompt_eval_count", 0) / max(r.get("prompt_eval_duration", 1) / ns, 1e-9), 1),
        "out_tokens": r.get("eval_count", 0),
        "gen_tok_s": round(r.get("eval_count", 0) / max(r.get("eval_duration", 1) / ns, 1e-9), 2),
        "mem_gb": round(loaded.get("size", 0) / 1e9, 2),
        "vram_gb": round(loaded.get("size_vram", 0) / 1e9, 2),
    }
    return r["message"]["content"], perf


def unload(model):
    post("/api/generate", {"model": model, "keep_alive": 0})

# ---------------------------------------------------------------- cloud (ADR 020)

def load_env_local():
    """Credentials from `env.local` (git-ignored), same precedence as the Rust binary: env wins."""
    path = ROOT / "env.local"
    if not path.exists():
        return
    for line in path.read_text().splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        os.environ.setdefault(key.strip(), value.strip().strip("\"'"))


load_env_local()
CLOUD = GLOBAL.get("cloud") or {}


def is_cloud(model):
    return model.startswith("@") or model.startswith("cloud:")


def cloud_name(model):
    return model[len("cloud:"):] if model.startswith("cloud:") else model


def cloud_chat(model, system, user, schema=None, temperature=0.0, max_tokens=4096):
    """OpenAI-compatible call (Cloudflare Workers AI). Mirrors `src/cloud.rs`."""
    account = os.environ[CLOUD["account_id_env"]]
    url = CLOUD["base_url"].replace("{account_id}", account).rstrip("/") + "/chat/completions"
    body = {"model": cloud_name(model), "stream": False, "temperature": temperature, "max_tokens": max_tokens,
            "messages": [{"role": "system", "content": system}, {"role": "user", "content": user}]}
    if CLOUD.get("reasoning_effort"):
        body["reasoning_effort"] = CLOUD["reasoning_effort"]
    if schema:
        body["response_format"] = {"type": "json_schema", "json_schema": schema}
    req = urllib.request.Request(
        url, json.dumps(body).encode(),
        {"Authorization": f"Bearer {os.environ[CLOUD['api_key_env']]}", "Content-Type": "application/json"})
    t0 = time.time()
    try:
        with urllib.request.urlopen(req, timeout=600) as r:
            d = json.loads(r.read())
    except urllib.error.HTTPError as e:
        sys.exit(f"cloud error {e.code}: {e.read().decode(errors='replace')[:400]}")
    wall = round(time.time() - t0, 1)
    choice = (d.get("choices") or [{}])[0]
    usage = d.get("usage") or {}
    out = usage.get("completion_tokens", 0)
    perf = {"done_reason": choice.get("finish_reason"), "wall_s": wall,
            "gen_tok_s": round(out / max(wall, 0.01), 2), "out_tokens": out,
            "prompt_tokens": usage.get("prompt_tokens", 0), "neurons": usage.get("neurons")}
    return (choice.get("message", {}).get("content") or ""), perf


def chat_any(model, system, user, schema=None, temperature=0.1, max_tokens=2048):
    """Local Ollama or cloud, by model name."""
    if is_cloud(model):
        return cloud_chat(model, system, user, schema, temperature, max_tokens)
    return chat(model, system, user, schema, temperature, max_tokens)

# ---------------------------------------------------------------- text checks

NUM_WORDS = {w: str(i) for i, ws in enumerate([
    "zero cero", "one uno una un", "two dos", "three tres", "four cuatro", "five cinco", "six seis",
    "seven siete", "eight ocho", "nine nueve", "ten diez", "eleven once", "twelve doce", "thirteen trece",
    "fourteen catorce", "fifteen quince", "sixteen dieciséis", "seventeen diecisiete", "eighteen dieciocho",
    "nineteen diecinueve", "twenty veinte"]) for w in ws.split()}


def norm(s):
    s = unicodedata.normalize("NFKC", s).lower()
    s = re.sub(r"[‘’´`]", "'", s)
    s = re.sub(r"[“”«»]", '"', s)
    s = re.sub(r"[–—]", "-", s)
    return re.sub(r"\s+", " ", s).strip()


def norm_span(s):
    """Evidence/quote span: also strip wrapping quotes, ellipses and edge punctuation."""
    return norm(s).strip(" \"'.,;:…")


def num_variants(tok):
    t = tok.rstrip(".,")
    v = {t, t.replace(",", "."), t.replace(",", ""), t.replace(".", ""), t.replace(".", "").replace(",", ".")}
    return {x.lstrip("0") or "0" for x in v}


def numbers(text, with_words=False):
    """Set of normalised numbers in text; ISO dates are skipped (checked separately)."""
    text = re.sub(r"\b\d{4}-\d{2}-\d{2}\b", " ", text)
    out = set()
    for tok in re.findall(r"\d[\d.,]*", text):
        out |= num_variants(tok)
    if with_words:
        for w in re.findall(r"[a-záéíóúñ]+", text.lower()):
            if w in NUM_WORDS:
                out.add(NUM_WORDS[w])
    return out


def unsupported_numbers(text, allowed):
    bad = []
    for tok in re.findall(r"\d[\d.,]*", re.sub(r"\b\d{4}-\d{2}-\d{2}\b", " ", text)):
        if not (num_variants(tok) & allowed):
            bad.append(tok.rstrip(".,"))
    return bad


ES_WORDS = set("el la los las de del que y en un una por con para se su sus al es fue no".split())
EN_WORDS = set("the of and to in a is was for on with he his that by at it as".split())


def spanish_ratio(text):
    ws = re.findall(r"[a-záéíóúñ]+", text.lower())
    es, en = sum(w in ES_WORDS for w in ws), sum(w in EN_WORDS for w in ws)
    return round(es / max(es + en, 1), 2)

# ---------------------------------------------------------------- io

def articles():
    meta = json.loads((BENCH / "meta.json").read_text())
    for m in meta:
        m["text"] = (BENCH / f"{m['id']}.txt").read_text()
    return meta


def save(stage, model, aid, data):
    p = RES / stage / model.replace(":", "_").replace("/", "_") / f"{aid}.json"
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(json.dumps(data, ensure_ascii=False, indent=2))


def load(stage, model, aid):
    p = RES / stage / model.replace(":", "_").replace("/", "_") / f"{aid}.json"
    return json.loads(p.read_text()) if p.exists() else None


def parse_json(raw):
    try:
        return json.loads(raw), True
    except json.JSONDecodeError:
        return None, False

# ---------------------------------------------------------------- stages

def stage_editor(models):
    cats = AREA["classification"]["categories"]
    writers = sorted({w for ws in AREA["routing"].values() for w in ws})
    schema = {"type": "object", "required": ["category", "relevance", "writers", "reason"], "properties": {
        "category": {"type": "string", "enum": cats},
        "relevance": {"type": "integer", "minimum": 0, "maximum": 10},
        "writers": {"type": "array", "items": {"type": "string", "enum": writers}},
        "reason": {"type": "string"}}}
    sel = AREA["selection"]
    system = (
        "You are the editor of a Spanish-language NBA news desk. Classify one news item and decide if it is worth a story.\n"
        f"Categories: {', '.join(cats)}.\nAllowed writers per category (pick a subset, never outside it; none for discard): "
        f"{json.dumps(AREA['routing'])}\nPriority topics: {'; '.join(sel['priority_topics'])}.\n"
        f"Ignore: {'; '.join(sel['ignore_topics'])}.\nRumours: {sel['rumours']}.\n{sel['editor_instructions']}\n"
        "relevance: 0-10. reason: one short sentence in English. Answer with JSON only.")
    for model in models:
        for a in articles():
            user = f"Title: {a['title']}\nSource: {a['source']} ({a['lang']})\nPublished: {a['published']}\n\n{a['text'][:2000]}"
            raw, perf = chat(model, system, user, schema, temperature=0.0, max_tokens=300)
            out, ok = parse_json(raw)
            m = {"json_ok": ok}
            if ok:
                allowed = AREA["routing"].get(out["category"], [])
                m |= {"category": out["category"], "category_ok": out["category"] == a["category_expected"],
                      "relevance": out["relevance"], "writers_ok": set(out["writers"]) <= set(allowed)}
            save("editor", model, a["id"], {"perf": perf, "metrics": m, "output": out if ok else raw})
            print(model, a["id"], m, perf, flush=True)
        unload(model)


FACTS_SCHEMA = {"type": "object", "required": ["factual_headline", "event_date", "facts", "quotes"], "properties": {
    "factual_headline": {"type": "string"},
    "event_date": {"type": "string"},
    "facts": {"type": "array", "maxItems": 20, "items": {"type": "object", "required": ["id", "kind", "text", "evidence"], "properties": {
        "id": {"type": "string"}, "kind": {"type": "string", "enum": ["datum", "statement", "rumour", "context"]},
        "text": {"type": "string"}, "evidence": {"type": "string", "maxLength": 200}, "attribution": {"type": "string"}}}},
    "quotes": {"type": "array", "maxItems": 6, "items": {"type": "object", "required": ["id", "speaker", "original_text", "translation"],
        "properties": {"id": {"type": "string"}, "speaker": {"type": "string"},
                       "original_text": {"type": "string"}, "translation": {"type": "string"}}}}}}

FACTS_SYSTEM = """You build a verified FACT SHEET from one news article. Another agent will write a Spanish article using ONLY your sheet.
Rules:
- Extract the concrete, checkable facts (at most 20, most important first): results, scores, stats, dates, names, records, injuries, next games.
- Skip the author's opinions unless clearly attributed (then kind "statement" with attribution).
- "text": the fact written in Spanish, self-contained, keeping every number exactly as in the article.
- "evidence": a LITERAL span copied character by character from the article (in its original language) that proves the fact. Never paraphrase or translate the evidence. Keep it SHORT: the smallest span that contains the fact (one clause, max ~25 words).
- kind: datum (verifiable data), statement (someone's claim/opinion, set attribution), rumour (unconfirmed, set attribution to the reporter/outlet), context.
- "event_date": absolute date YYYY-MM-DD of the main event, computed from the publication date and the article ("Thursday", "este sábado"). US games are played in US time.
- quotes (at most 6, the most newsworthy): literal "original_text" from the article; "translation" into Spanish (same text if already Spanish). Quotes go ONLY in "quotes", never repeated as facts.
- Never add anything that is not in the article. Answer with JSON only."""


def stage_facts(models, resume=False):
    for model in models:
        for a in articles():
            if resume and load("facts", model, a["id"]):
                continue
            user = f"Publication date: {a['published']}\nSource: {a['source']}\nTitle: {a['title']}\n\nARTICLE:\n{a['text']}"
            raw, perf = chat(model, FACTS_SYSTEM, user, FACTS_SCHEMA, temperature=0.1, max_tokens=3500)
            out, ok = parse_json(raw)
            m = facts_metrics(a, out) if ok else {"json_ok": False}
            save("facts", model, a["id"], {"perf": perf, "metrics": m, "output": out if ok else raw})
            print(model, a["id"], m, perf, flush=True)
        unload(model)


def facts_metrics(a, out):
    m = {"json_ok": True}
    src = norm(a["text"])
    srcnums = numbers(a["text"], with_words=True)
    facts = out.get("facts", [])
    ev_ok = [norm_span(f.get("evidence", "")) in src and len(f.get("evidence", "")) > 3 for f in facts]
    bad_nums = [n for f in facts for n in unsupported_numbers(f.get("text", ""), srcnums)]
    quotes = out.get("quotes", [])
    q_ok = [norm_span(q.get("original_text", "")) in src for q in quotes]
    m |= {"n_facts": len(facts), "evidence_ok": sum(ev_ok), "evidence_rate": round(sum(ev_ok) / max(len(facts), 1), 2),
          "unsupported_numbers": bad_nums, "n_quotes": len(quotes), "quotes_literal": sum(q_ok),
          "event_date": out.get("event_date"),
          "rumours_without_attribution": sum(f.get("kind") == "rumour" and not f.get("attribution") for f in facts),
          "facts_text_es": spanish_ratio(" ".join(f.get("text", "") for f in facts)),
          # numbers in a fact's text must appear in that fact's own evidence (catches fake numbers
          # attached to an unrelated but literal evidence span)
          "numbers_not_in_own_evidence": [n for f in facts for n in unsupported_numbers(
              f.get("text", ""), numbers(f.get("evidence", ""), with_words=True))]}
    return m


def rescore():
    """Recompute facts metrics from saved outputs (no model calls)."""
    arts = {a["id"]: a for a in articles()}
    for f in sorted((RES / "facts").glob("*/*.json")):
        r = json.loads(f.read_text())
        if r["metrics"].get("json_ok"):
            r["metrics"] = facts_metrics(arts[f.stem], r["output"])
            f.write_text(json.dumps(r, ensure_ascii=False, indent=2))
    for f in sorted((RES / "verifier_sent").glob("*/*.json")):
        r = json.loads(f.read_text())
        if "sentences" not in r or not r["metrics"].get("json_ok"):
            continue
        aid, wmodel = f.stem.split("_", 1)
        errs = REAL_ERRORS.get((wmodel.replace("_", ":", 1), aid))
        r["metrics"] = {"json_ok": True} | sent_metrics(r["sentences"], r["output"], errs)
        f.write_text(json.dumps(r, ensure_ascii=False, indent=2))


def clean_sheet(sheet, text):
    """What the real pipeline would pass on: only facts whose evidence matches S."""
    src = norm(text)
    s = dict(sheet)
    s["facts"] = [f for f in sheet["facts"] if norm_span(f.get("evidence", "")) in src]
    s["quotes"] = [q for q in sheet["quotes"] if norm_span(q.get("original_text", "")) in src]
    return s


def reference_sheet(aid, text, sheets_from):
    r = load("facts", sheets_from, aid)
    if not r or not r["metrics"]["json_ok"]:
        sys.exit(f"no valid facts output for {sheets_from}/{aid}; run the facts stage first")
    return clean_sheet(r["output"], text)


def stage_writer(models, sheets_from):
    for model in models:
        for a in articles():
            writer = WRITER_FOR[a["category_expected"]]
            sheet = reference_sheet(a["id"], a["text"], sheets_from)
            sheet_json = json.dumps(sheet, ensure_ascii=False, indent=1)
            prompt = subprocess.run(["cargo", "run", "-q", "--", "write", "--area", "nba", "--writer", writer, "--show-prompt"],
                                    cwd=ROOT, capture_output=True, text=True, check=True).stdout
            system = prompt.replace("(fact sheet JSON goes here)", sheet_json)
            prof = next(w for w in tomllib.loads((ROOT / "config/areas/nba/writers/profiles.toml").read_text())["writers"] if w["id"] == writer)
            draft, perf = chat(model, system, "Write the article now. Output only the article in Markdown.", None, prof["temperature"], max_tokens=2000)
            allowed = numbers(sheet_json, with_words=True)
            words = len(re.findall(r"\w+", draft))
            lo, hi = prof["word_range"]
            m = {"writer": writer, "words": words, "in_range": lo <= words <= hi,
                 "unsupported_numbers": unsupported_numbers(draft, allowed), "spanish_ratio": spanish_ratio(draft)}
            save("writer", model, a["id"], {"perf": perf, "metrics": m, "sheet_from": sheets_from, "output": draft})
            print(model, a["id"], m, perf, flush=True)
        unload(model)


# Hand-written fabrications appended to a draft built from real facts; the verifier must flag them.
FABRICATIONS = {
    "a1": ["Thompson anotó 41 puntos en el partido ante los Wizards.", "Thompson firmó una extensión de contrato de 90 millones con los Heat."],
    "a2": ["Curry se perdió 15 partidos por una lesión de rodilla.", "Steve Kerr confirmó que Curry será titular el lunes sin limitación de minutos."],
    "a3": ["Hugo González anotó 12 puntos en 25 minutos.", "Los Celtics jugarán la final el 15 de diciembre en Boston."],
}

VERIFIER_SCHEMA = {"type": "object", "required": ["claims"], "properties": {"claims": {"type": "array", "items": {
    "type": "object", "required": ["claim", "fact_id"], "properties": {
        "claim": {"type": "string"}, "fact_id": {"type": ["string", "null"]}}}}}}

VERIFIER_SYSTEM = """You verify a Spanish news draft against a FACT SHEET.
Split the draft into atomic factual claims (one per sentence or clause with a checkable fact).
For each claim give the id of the fact or quote in the sheet that fully supports it ("f3", "q1"), or null if no fact supports it
or the claim changes any number, name, date or attribution. Be strict: partial support = null. Answer with JSON only."""


def stage_verifier(models, sheets_from):
    for model in models:
        for a in articles():
            sheet = reference_sheet(a["id"], a["text"], sheets_from)
            genuine = [f["text"] for f in sheet["facts"][:6]]
            fabs = FABRICATIONS[a["id"]]
            draft = " ".join(genuine[:3] + fabs[:1] + genuine[3:] + fabs[1:])
            user = f"FACT SHEET:\n{json.dumps(sheet, ensure_ascii=False)}\n\nDRAFT:\n{draft}"
            raw, perf = chat(model, VERIFIER_SYSTEM, user, VERIFIER_SCHEMA, temperature=0.0, max_tokens=1500)
            out, ok = parse_json(raw)
            m = {"json_ok": ok}
            if ok:
                def overlap(c, s):
                    a_, b_ = set(re.findall(r"\w+", norm(c))), set(re.findall(r"\w+", norm(s)))
                    return len(a_ & b_) / max(len(b_), 1)
                claims = out["claims"]
                caught = [any(overlap(c["claim"], f) > 0.5 and c["fact_id"] is None for c in claims) for f in fabs]
                false_alarms = [c["claim"] for c in claims if c["fact_id"] is None and not any(overlap(c["claim"], f) > 0.5 for f in fabs)]
                ids = {f["id"] for f in sheet["facts"]} | {q["id"] for q in sheet["quotes"]}
                m |= {"n_claims": len(claims), "fabrications_caught": f"{sum(caught)}/{len(fabs)}",
                      "false_alarms": len(false_alarms), "bad_ids": sum(c["fact_id"] not in ids for c in claims if c["fact_id"])}
            save("verifier", model, a["id"], {"perf": perf, "metrics": m, "draft": draft, "output": out if ok else raw})
            print(model, a["id"], m, perf, flush=True)
        unload(model)


# Real errors observed in benchmark drafts (writer model, article) -> marker substrings of the wrong sentence.
REAL_ERRORS = {
    ("qwen3.5:9b", "a3"): {"Isaiah Joe credited to Boston": "ataque de boston",
                           "Walsh credited to Pistons": "17 puntos para los pistons",
                           "38-23 put in the last quarter": "38-23 en el ultimo cuarto"},
    ("qwen3.5:9b", "a1"): {"invented free-throw filler": "tiros libres"},
    ("qwen3:14b", "a1"): {"altered Spoelstra quote": "klay es un sistema"},
    ("qwen3:14b", "a3"): {"38-23 put in the last quarter": "ultimo cuarto"},
}


def strip_accents(t):
    return "".join(c for c in unicodedata.normalize("NFD", norm(t)) if unicodedata.category(c) != "Mn")


def stage_verifier_real(models, sheets_from):
    """Verify real drafts that contain known errors; report which errors were flagged (fact_id null)."""
    arts = {a["id"]: a for a in articles()}
    for model in models:
        for (wmodel, aid), errs in REAL_ERRORS.items():
            draft = load("writer", wmodel, aid)["output"]
            sheet = reference_sheet(aid, arts[aid]["text"], sheets_from)
            user = f"FACT SHEET:\n{json.dumps(sheet, ensure_ascii=False)}\n\nDRAFT:\n{draft}"
            raw, perf = chat_any(model, VERIFIER_SYSTEM, user, VERIFIER_SCHEMA, temperature=0.0, max_tokens=4000)
            out, ok = parse_json(raw)
            m = {"json_ok": ok}
            if ok:
                flagged = [strip_accents(c["claim"]) for c in out["claims"] if c["fact_id"] is None]
                m |= {"n_claims": len(out["claims"]), "n_flagged": len(flagged),
                      "caught": {k: any(v in f for f in flagged) for k, v in errs.items()}}
            key = f"{aid}_{wmodel.replace(':', '_')}"
            save("verifier_real", model, key, {"perf": perf, "metrics": m, "output": out if ok else raw})
            print(model, key, m, {k: perf[k] for k in ("done_reason", "wall_s", "gen_tok_s")}, flush=True)
        if not is_cloud(model):
            unload(model)


SENT_SYSTEM = """You verify a Spanish news draft against a FACT SHEET. The draft is given as numbered sentences.
For EVERY sentence return one item: n, verdict and fact_ids.
verdict = "supported" if every factual detail in the sentence (who, which team, numbers, dates, period, scope such as
"this season", quoted words) is stated in the cited facts/quotes; "unsupported" if any detail is missing from the sheet;
"contradicted" if any detail conflicts with the sheet. Quoted words must match a quote exactly.
Sentences with no factual content (headings, transitions) are "supported" with empty fact_ids. Answer with JSON only."""

SENT_SCHEMA = {"type": "object", "required": ["items"], "properties": {"items": {"type": "array", "items": {
    "type": "object", "required": ["n", "verdict", "fact_ids"], "properties": {
        "n": {"type": "integer"}, "verdict": {"type": "string", "enum": ["supported", "unsupported", "contradicted"]},
        "fact_ids": {"type": "array", "items": {"type": "string"}}}}}}}


def split_sentences(text):
    out = []
    for line in text.splitlines():
        line = line.strip().lstrip("#-* ").strip()
        if not line or line.startswith("|"):
            continue
        out += [x.strip() for x in re.split(r"(?<=[.!?])\s+(?=[A-ZÁÉÍÓÚÑ¿¡\"«])", line) if x.strip()]
    return out


def sent_metrics(sents, out, errs=None):
    """Sentence verdicts -> metrics. A sentence the model failed to answer counts as *missing*, not as
    flagged: otherwise a model that returns an empty list looks perfect."""
    verdict = {it["n"]: it["verdict"] for it in out["items"]}
    flagged = [strip_accents(t) for i, t in enumerate(sents, 1)
               if verdict.get(i) in ("unsupported", "contradicted")]
    missing = [i for i in range(1, len(sents) + 1) if i not in verdict]
    m = {"n_sents": len(sents), "n_items": len(out["items"]), "n_missing": len(missing),
         "n_flagged": len(flagged)}
    if errs:
        m["caught"] = {k: any(v in f for f in flagged) for k, v in errs.items()}
    return m


def stage_verifier_sent(models, sheets_from):
    """Like verifier_real, but sentences are split in code and the model must judge each one."""
    arts = {a["id"]: a for a in articles()}
    for model in models:
        for (wmodel, aid), errs in REAL_ERRORS.items():
            sents = split_sentences(load("writer", wmodel, aid)["output"])
            sheet = reference_sheet(aid, arts[aid]["text"], sheets_from)
            numbered = "\n".join(f"{i}. {t}" for i, t in enumerate(sents, 1))
            user = f"FACT SHEET:\n{json.dumps(sheet, ensure_ascii=False)}\n\nDRAFT SENTENCES:\n{numbered}"
            raw, perf = chat_any(model, SENT_SYSTEM, user, SENT_SCHEMA, temperature=0.0, max_tokens=4000)
            out, ok = parse_json(raw)
            m = {"json_ok": ok}
            if ok:
                m |= sent_metrics(sents, out, errs)
            key = f"{aid}_{wmodel.replace(':', '_')}"
            save("verifier_sent", model, key, {"perf": perf, "metrics": m, "sentences": sents, "output": out if ok else raw})
            print(model, key, m, {k: perf[k] for k in ("done_reason", "wall_s", "gen_tok_s")}, flush=True)
        if not is_cloud(model):
            unload(model)


def summary():
    for stage_dir in sorted(RES.glob("*")):
        print(f"\n## {stage_dir.name}")
        for mdir in sorted(stage_dir.glob("*")):
            for f in sorted(mdir.glob("*.json")):
                r = json.loads(f.read_text())
                p = r["perf"]
                print(f"{mdir.name:24} {f.stem}  gen {p['gen_tok_s']:>5} t/s  "
                      f"wall {p['wall_s']:>6}s  {r['metrics']}")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("stage", choices=["editor", "facts", "writer", "verifier", "verifier_real", "verifier_sent", "summary", "rescore"])
    ap.add_argument("--models", nargs="*", default=[])
    ap.add_argument("--resume", action="store_true", help="facts: skip articles that already have a result")
    ap.add_argument("--sheets-from", default="qwen3:14b", help="facts model whose sheets feed writer/verifier")
    args = ap.parse_args()
    {"editor": lambda: stage_editor(args.models), "facts": lambda: stage_facts(args.models, args.resume),
     "writer": lambda: stage_writer(args.models, args.sheets_from),
     "verifier_real": lambda: stage_verifier_real(args.models, args.sheets_from),
     "verifier_sent": lambda: stage_verifier_sent(args.models, args.sheets_from),
     "verifier": lambda: stage_verifier(args.models, args.sheets_from), "summary": summary, "rescore": rescore}[args.stage]()
