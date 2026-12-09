import base64, html, json, os, re, subprocess, sys, time, urllib.request
from i18n import L
from datetime import datetime

REPO = os.environ.get("CARDS_REPO", "erkamyaman/rust-anything")
OWNER = REPO.split("/")[0].lower()
HERE = os.path.dirname(os.path.abspath(__file__))
WORK = os.environ.get("CARDS_WORK", HERE)
OUT = os.path.join(WORK, "out")
LOGO = os.path.join(HERE, "crab-icon.png")
LOGO_SMALL = os.path.join(HERE, "crab-64.png")
CHROME = os.environ.get("CHROME", "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
CACHE = os.path.join(WORK, ".cache.json")
TIERS = [(50, "Top contributor"), (10, "Core contributor"), (0, "Contributor")]
TIERS_ZH = {"Maintainer": "维护者", "Top contributor": "顶级贡献者", "Core contributor": "核心贡献者", "Contributor": "贡献者"}
LANGS = json.load(open(os.path.join(HERE, "langs.json")))
CJK = re.compile(r"[一-鿿]")


def gh(*args):
    return subprocess.run(["gh", "api", *args], check=True, capture_output=True, text=True).stdout


def load(fresh=False):
    if not fresh and os.path.exists(CACHE) and time.time() - os.path.getmtime(CACHE) < 3600:
        return json.load(open(CACHE))
    people = [c for page in json.loads(gh(f"repos/{REPO}/contributors?per_page=100", "--paginate", "--slurp"))
              for c in page if c["type"] == "User"]
    prs = json.loads(subprocess.run(["gh", "pr", "list", "-R", REPO, "--state", "merged", "--limit", "5000",
                                     "--json", "author,mergedAt"], check=True, capture_output=True, text=True).stdout)
    merged = {}
    for p in prs:
        login = (p["author"] or {}).get("login", "").lower()
        m = merged.setdefault(login, {"n": 0, "first": p["mergedAt"]})
        m["n"] += 1
        m["first"] = min(m["first"], p["mergedAt"])
    added = {}
    for _ in range(10):
        raw = gh(f"repos/{REPO}/stats/contributors").strip()
        if raw.startswith("["):
            added = {r["author"]["login"].lower(): sum(w["a"] for w in r["weeks"]) for r in json.loads(raw) if r["author"]}
            break
        time.sleep(5)
    stars = json.loads(gh(f"repos/{REPO}"))["stargazers_count"]
    data = {"people": people, "merged": merged, "added": added, "stars": stars}
    json.dump(data, open(CACHE, "w"))
    return data


def stats(login, data):
    people = data["people"]
    me = next(c for c in people if c["login"].lower() == login.lower())
    user = json.loads(gh(f"users/{me['login']}"))
    m = data["merged"].get(login.lower(), {"n": 0, "first": None})
    added = data["added"].get(login.lower())
    stars = data["stars"]
    tier = "Maintainer" if login.lower() == OWNER else next(t for n, t in TIERS if m["n"] >= n)
    return {
        "login": me["login"], "name": user.get("name") or me["login"], "avatar_url": user["avatar_url"],
        "prs": m["n"], "commits": me["contributions"], "rank": people.index(me) + 1, "total": len(people),
        "first": m["first"], "added": f"+{added:,}" if added else "-",
        "stars": f"{stars / 1000:.1f}K" if stars >= 1000 else str(stars), "tier": tier,
        "lang": LANGS.get(me["login"]) or ("zh" if CJK.search((user.get("name") or "") + (user.get("bio") or "")) else "ask"),
    }


def labels(s, lang):
    d = datetime.fromisoformat(s["first"].replace("Z", "+00:00")) if s["first"] else None
    if lang in L:
        t = L[lang]
        n = s["prs"] or s["commits"]
        claim = (t["claim_pr"] if s["prs"] else t["claim_commit"]).format(n=n)
        if s["tier"] == "Maintainer":
            claim = t["maint"]
        return {"lang": t["html"], "tier": t["tiers"][s["tier"]], "since": d.strftime(t["date"]) if d else "-",
                "l_claim": claim, "l_rank": t["rank"].format(total=s["total"]), "l_added": t["added"],
                "l_since": t["since"], "l_stars": t["stars"]}
    n, noun = (s["prs"], "pull requests merged") if s["prs"] else (s["commits"], "commits")
    if n == 1:
        noun = "pull request merged" if s["prs"] else "commit"
    claim = f"<b>{n}</b> {noun} into Rust Anything"
    if s["tier"] == "Maintainer":
        claim = "Creator and maintainer of Rust Anything"
    return {"lang": "en", "since": d.strftime("%b %-d, %Y") if d else "-", "l_claim": claim,
            "l_rank": f"of {s['total']} contributors", "l_added": "lines added", "l_since": "first merge",
            "l_stars": "stars on the repo"}


def render_cards(s, out, lang="en"):
    avatar = os.path.join(out, ".avatar.png")
    if not os.path.exists(avatar):
        sep = "&" if "?" in s["avatar_url"] else "?"
        urllib.request.urlretrieve(s["avatar_url"] + sep + "s=460", avatar)
    tpl = open(os.path.join(HERE, "card.html")).read()
    suffix = "" if lang == "en" else f"-{lang}"
    for theme in ("dark", "light"):
        page_html = tpl
        fill = dict(s, **labels(s, lang), theme=theme, logo="file://" + LOGO, avatar="file://" + avatar,
                    name=html.escape(s["name"]), login=html.escape(s["login"]))
        for k, v in fill.items():
            page_html = page_html.replace("{{" + k + "}}", str(v))
        page = os.path.join(out, f".card-{theme}.html")
        open(page, "w").write(page_html)
        subprocess.run([CHROME, "--headless=new", "--disable-gpu", "--hide-scrollbars", "--force-device-scale-factor=2",
                        "--allow-file-access-from-files", "--window-size=1200,675",
                        f"--screenshot={out}/card-{theme}{suffix}.png", "file://" + page], check=True, capture_output=True)
        os.remove(page)


def text_width(t, size=11):
    narrow, wide = set("fijlrtI1 .,:'"), set("mwMW@")
    return sum(size * (0.36 if c in narrow else 0.92 if c in wide else 0.64) for c in t)


def badge(tier):
    crab = base64.b64encode(open(LOGO_SMALL, "rb").read()).decode()
    left_text, right_text = "Rust Anything", tier
    lw = 26 + text_width(left_text) + 8
    rw = text_width(right_text) + 16
    w = lw + rw
    return f'''<svg xmlns="http://www.w3.org/2000/svg" width="{w:.0f}" height="20" role="img" aria-label="{left_text}: {right_text}">
<title>{left_text}: {right_text}</title>
<defs><linearGradient id="r" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffa36a"/><stop offset="1" stop-color="#ff6a1f"/></linearGradient>
<clipPath id="c"><rect width="{w:.0f}" height="20" rx="4"/></clipPath></defs>
<g clip-path="url(#c)"><rect width="{lw:.0f}" height="20" fill="#15181d"/><rect x="{lw:.0f}" width="{rw:.0f}" height="20" fill="url(#r)"/></g>
<image x="4" y="1" width="18" height="18" href="data:image/png;base64,{crab}"/>
<g font-family="Verdana,DejaVu Sans,Geneva,sans-serif" font-size="11" font-weight="bold">
<text x="{26 + text_width(left_text) / 2:.1f}" y="14" text-anchor="middle" fill="#f4f5f2">{left_text}</text>
<text x="{lw + rw / 2:.1f}" y="14" text-anchor="middle" fill="#1a0d05">{right_text}</text></g>
</svg>
'''


def build(login, data):
    s = stats(login, data)
    out = os.path.join(OUT, s["login"])
    os.makedirs(out, exist_ok=True)
    render_cards(s, out)
    if s["lang"] in L:
        render_cards(s, out, s["lang"])
    open(os.path.join(out, "badge.svg"), "w").write(badge(s["tier"]))
    json.dump(s, open(os.path.join(out, "stats.json"), "w"), indent=2, ensure_ascii=False)
    return s


if __name__ == "__main__":
    data = load(fresh="--fresh" in sys.argv)
    logins = [a for a in sys.argv[1:] if not a.startswith("--")]
    if "--all" in sys.argv:
        logins = [c["login"] for c in data["people"]]
    for login in logins:
        s = build(login, data)
        print(f"{s['rank']:>3} {s['login']:<28} {s['tier']:<17} prs={s['prs']} lang={s['lang']}", flush=True)
