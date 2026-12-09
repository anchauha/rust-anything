import json, os, sys
from i18n import L
from make import OUT, REPO

RAW = f"https://raw.githubusercontent.com/{REPO}/contributors"
HOME = f"https://github.com/{REPO}"
TIER_ZH = {"Maintainer": "维护者", "Top contributor": "顶级贡献者", "Core contributor": "核心贡献者", "Contributor": "贡献者"}
EXTRA = {
    "XiaoBinGan": "Thank you, Alben, for the [Juejin article](https://juejin.cn/post/7713510606993571875) too. It explains the project better than we do.",
}


def body(login):
    s = json.load(open(os.path.join(OUT, login, "stats.json")))
    l = s["login"]
    work = f"{s['prs']} merged pull request{'s' if s['prs'] != 1 else ''}" if s["prs"] else f"{s['commits']} commit{'s' if s['commits'] != 1 else ''}"
    badge = f"[![Rust Anything: {s['tier']}]({RAW}/{l}/badge.svg)]({HOME}/commits?author={l})"
    out = [f"### @{l}: {s['tier']}", "",
           f"Thank you for {work}. That puts you at #{s['rank']} of {s['total']} contributors."]
    if l in EXTRA:
        out += ["", EXTRA[l]]
    out += ["", "**Badge** for your profile README:", "", "```md", badge, "```", "", badge, "",
            "**Cards** to share on your social media (download either one):", "",
            f"![{l}'s Rust Anything card, dark]({RAW}/{l}/card-dark.png)", "",
            f"![{l}'s Rust Anything card, light]({RAW}/{l}/card-light.png)"]
    tier = s["tier"].lower()
    art = "an" if tier[0] in "aeiou" else "a"
    if s["tier"] == "Maintainer":
        cap = "I build Rust Anything, an open source tool that ports your app to Rust and proves the port still behaves the same."
    else:
        cap = f"I'm {art} {tier} to Rust Anything: {work}, #{s['rank']} of {s['total']} contributors. It ports your app to Rust and proves the port still behaves the same."
    out += ["", "**Caption** to paste with your card:", "", "```text", cap + "\n\n" + HOME, "```"]
    lang = s.get("lang")
    if lang in L:
        t = L[lang]
        n = s["prs"] or s["commits"]
        w = (t["work_pr"] if s["prs"] else t["work_commit"]).format(n=n)
        native = t["cap"].format(work=w, rank=s["rank"], total=s["total"], tier=t["tiers"][s["tier"]])
        out += ["", t["cards"], "",
                f"![{l}'s Rust Anything card, dark, {t['name']}]({RAW}/{l}/card-dark-{lang}.png)", "",
                f"![{l}'s Rust Anything card, light, {t['name']}]({RAW}/{l}/card-light-{lang}.png)", "",
                t["cap_h"], "", "```text", native + "\n\n" + HOME, "```"]
    elif lang == "ask":
        out += ["", "**What's your native language?** Reply here and we'll make your cards and caption in it too."]
    return "\n".join(out) + "\n"


if __name__ == "__main__":
    for login in sys.argv[1:]:
        print(body(login))
