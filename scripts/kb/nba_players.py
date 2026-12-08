#!/usr/bin/env python3
"""Build a KB import file for NBA players: current rosters from NBA.com + identity from Wikidata.

Sources and rules: ADR 009 (amendments) and ADR 011.
- Current team (`plays_for`, no `since`) comes from the NBA.com team page roster (`roster_url` of each
  team card in kb/nba/teams/). robots.txt is checked; one request every 2 s.
- Identity comes from Wikidata (CC0), joined on the NBA.com player id (P3647): item id, English name,
  birth date (with its precision), nationality (only if exactly one), position (P413).
- Surnames are always ambiguous aliases; Wikidata aliases that do not contain the surname are not
  written to cards, only listed under `review` for a human (nicknames, junk).

Output: data/kb-import/nba-players-<date>.json, then
    cargo run -- kb import --area nba data/kb-import/nba-players-<date>.json [--dry-run]

Stdlib only. Run from the repo root: python3 scripts/kb/nba_players.py
"""
import datetime as dt
import json
import pathlib
import re
import sys
import time
import tomllib
import unicodedata
import urllib.parse
import urllib.request
import urllib.robotparser

ROOT = pathlib.Path(__file__).resolve().parents[2]
TEAMS = ROOT / "kb" / "nba" / "teams"
OUT_DIR = ROOT / "data" / "kb-import"
NBA_UA = "LocalNewsroom/0.1 (internal use)"  # same UA as the fetcher (config/global.toml)
WD_UA = "newsroom/0.1 (https://github.com/pepeajc/newsroom) python-urllib"  # Wikimedia UA policy
SPARQL = "https://query.wikidata.org/sparql"
DELAY_S = 2.0
WD_BATCH = 150

POSITIONS = {  # Wikidata P413 → short code; unknown positions are ignored
    "Q212413": "PG", "Q273199": "SG", "Q308879": "SF", "Q462471": "PF", "Q222052": "C",
    "Q798373": "G", "Q10498241": "F",
}
POS_ORDER = ["PG", "SG", "G", "SF", "F", "PF", "C"]
SUFFIXES = {"jr", "jr.", "sr", "sr.", "ii", "iii", "iv", "v"}


def fold(s: str) -> str:
    return unicodedata.normalize("NFKD", s).encode("ascii", "ignore").decode().lower()


def slug(s: str) -> str:
    return re.sub(r"[^a-z0-9]+", "-", fold(s).replace(".", "").replace("'", "")).strip("-")


def surname(name: str) -> str | None:
    words = [w for w in name.split() if fold(w) not in SUFFIXES]
    return words[-1] if len(words) >= 2 else None


def birth(dates: set[str]) -> str | None:
    """The single birth date, or the most precise one when the others are its prefixes."""
    best = max(dates, key=len, default=None)
    return best if best and all(best.startswith(d) for d in dates) else None


def words(s: str) -> list[str]:
    return re.split(r"[\s-]+", fold(s))


def front_matter(path: pathlib.Path) -> dict:
    text = path.read_text(encoding="utf-8")
    m = re.match(r"\+\+\+\n(.*?)\n\+\+\+", text, re.S)
    return tomllib.loads(m.group(1))


def get(url: str, ua: str, accept: str | None = None) -> str:
    headers = {"User-Agent": ua}
    if accept:
        headers["Accept"] = accept
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.read().decode("utf-8")


def fetch_rosters(teams: list[dict]) -> list[dict]:
    robots = urllib.robotparser.RobotFileParser()
    robots.parse(get("https://www.nba.com/robots.txt", NBA_UA).splitlines())
    players = []
    for i, t in enumerate(teams):
        url = t["roster_url"]
        if not robots.can_fetch(NBA_UA, url):
            sys.exit(f"robots.txt disallows {url}")
        if i:
            time.sleep(DELAY_S)
        html = get(url, NBA_UA)
        m = re.search(r'<script id="__NEXT_DATA__"[^>]*>(.*?)</script>', html, re.S)
        if not m:
            sys.exit(f"no __NEXT_DATA__ in {url}")
        roster = json.loads(m.group(1))["props"]["pageProps"]["team"]["roster"]
        for p in roster:
            players.append({"nba_id": str(p["PLAYER_ID"]), "nba_name": p["PLAYER"].strip(),
                            "team": t["id"], "team_name": t["name"], "url": url})
        print(f"{t['id']}: {len(roster)} players", file=sys.stderr)
    return players


def sparql(query: str) -> list[dict]:
    url = SPARQL + "?" + urllib.parse.urlencode({"query": query, "format": "json"})
    for attempt in range(3):
        try:
            data = json.loads(get(url, WD_UA, "application/sparql-results+json"))
            return [{k: v["value"] for k, v in b.items()} for b in data["results"]["bindings"]]
        except Exception as e:  # 429/502 under load: back off and retry
            print(f"SPARQL attempt {attempt + 1} failed: {e}", file=sys.stderr)
            time.sleep(10 * (attempt + 1))
    sys.exit("Wikidata query failed 3 times")


def wikidata(nba_ids: list[str]) -> dict[str, list[dict]]:
    """NBA.com id → list of Wikidata items (normally one)."""
    items: dict[str, dict] = {}
    for start in range(0, len(nba_ids), WD_BATCH):
        values = " ".join(json.dumps(i) for i in nba_ids[start:start + WD_BATCH])
        rows = sparql(f"""
SELECT ?p ?nbaid ?en ?birth ?bprec ?iso ?pos ?alias WHERE {{
  VALUES ?nbaid {{ {values} }}
  ?p wdt:P3647 ?nbaid .
  OPTIONAL {{ ?p rdfs:label ?en FILTER(lang(?en) = "en") }}
  OPTIONAL {{ ?p p:P569/psv:P569 [ wikibase:timeValue ?birth; wikibase:timePrecision ?bprec ] }}
  OPTIONAL {{ ?p wdt:P27/wdt:P297 ?iso }}
  OPTIONAL {{ ?p wdt:P413 ?pos }}
  OPTIONAL {{ ?p skos:altLabel ?alias FILTER(lang(?alias) = "en" || lang(?alias) = "es") }}
}}""")
        for r in rows:
            q = r["p"].rsplit("/", 1)[1]
            it = items.setdefault(q, {"q": q, "nba_id": r["nbaid"], "en": None, "births": set(),
                                      "isos": set(), "pos": set(), "aliases": set()})
            if r.get("en"):
                it["en"] = r["en"]
            if r.get("birth"):
                prec = int(r["bprec"])
                d = r["birth"][:10]
                it["births"].add(d if prec >= 11 else d[:7] if prec == 10 else d[:4])
            if r.get("iso"):
                it["isos"].add(r["iso"])
            if r.get("pos") and (code := POSITIONS.get(r["pos"].rsplit("/", 1)[1])):
                it["pos"].add(code)
            if r.get("alias"):
                it["aliases"].add(r["alias"].strip())
        time.sleep(DELAY_S)
    by_nba: dict[str, list[dict]] = {}
    for it in items.values():
        by_nba.setdefault(it["nba_id"], []).append(it)
    return by_nba


def build(players: list[dict], wd: dict[str, list[dict]], today: str) -> list[dict]:
    records, used_ids = [], set()
    for pl in players:
        review = []
        matches = wd.get(pl["nba_id"], [])
        it = matches[0] if len(matches) == 1 else None
        if len(matches) > 1:
            review.append(f"several Wikidata items share NBA.com id {pl['nba_id']}: "
                          + ", ".join(m["q"] for m in matches) + "; none used")
        elif not matches:
            review.append(f"no Wikidata item with NBA.com id {pl['nba_id']}")
        name = (it and it["en"]) or pl["nba_name"]
        aliases = []
        if fold(pl["nba_name"]) != fold(name):
            aliases.append(pl["nba_name"])
        last = surname(name)
        if it:
            for a in sorted(it["aliases"]):
                fa = fold(a)
                if fa in {fold(x) for x in [name, *aliases]}:
                    continue
                if last and set(words(last)) <= set(words(a)) and len(a.split()) <= 5 and not re.search(r"[\d\"()]", a):
                    aliases.append(a)
                else:
                    review.append(f"Wikidata alias not used: {a!r}")
        rid = slug(name)
        if rid in used_ids:
            b = it and birth(it["births"])
            birth_year = b and b[:4]
            rid = f"{rid}-{birth_year}" if birth_year else f"{rid}-{pl['nba_id']}"
        used_ids.add(rid)
        rec = {"id": rid, "kind": "player", "name": name, "aliases": aliases,
               "ambiguous_aliases": [last] if last and fold(last) != fold(name) else [],
               "relations": [{"kind": "plays_for", "target": pl["team"]}],
               "facts": [f"({today}) On the {pl['team_name']} roster. "
                         f"[source: NBA.com roster page {pl['url']}, checked {today}]"],
               "review": review}
        if it:
            rec["wikidata"] = it["q"]
            if len(it["isos"]) == 1:
                rec["nationality"] = next(iter(it["isos"]))
            elif it["isos"]:
                rec["facts"].append(f"({today}) Citizenship: {', '.join(sorted(it['isos']))}. "
                                    f"[source: Wikidata {it['q']}]")
            if b := birth(it["births"]):
                rec["birth_date"] = b
            elif it["births"]:
                review.append(f"conflicting birth dates on Wikidata: {sorted(it['births'])}; omitted")
            if it["pos"]:
                rec["position"] = "/".join(p for p in POS_ORDER if p in it["pos"])
        records.append(rec)
    return records


def main() -> None:
    today = dt.date.today().isoformat()
    teams = [front_matter(p) for p in sorted(TEAMS.glob("*.md"))]
    teams = [t for t in teams if t.get("roster_url")]
    players = fetch_rosters(teams)
    ids = sorted({p["nba_id"] for p in players})
    dup = len(players) - len(ids)
    if dup:
        print(f"warning: {dup} player(s) listed on more than one roster", file=sys.stderr)
    wd = wikidata(ids)
    records = build(players, wd, today)
    OUT_DIR.mkdir(parents=True, exist_ok=True)
    out = OUT_DIR / f"nba-players-{today}.json"
    out.write_text(json.dumps(records, ensure_ascii=False, indent=1) + "\n", encoding="utf-8")
    matched = sum(1 for r in records if "wikidata" in r)
    print(f"{len(records)} players ({matched} matched on Wikidata) → {out.relative_to(ROOT)}",
          file=sys.stderr)


if __name__ == "__main__":
    main()
