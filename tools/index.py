"""汇总 apps.txt 里所有 GitHub 仓库的发布信息，输出 index.json 的内容。
由 .github/workflows/index.yml 定时运行。只用标准库，令牌取自 GITHUB_TOKEN。"""
import json, os, pathlib, re, sys, time, urllib.request
from concurrent.futures import ThreadPoolExecutor

USEFUL = re.compile(r"(\.exe|\.dmg|\.appimage|mac[^/]*\.zip|linux-(x86_64|aarch64))$", re.I)

def fetch(repo):
    head = {"User-Agent": "ShibaWowo"}
    if os.environ.get("GITHUB_TOKEN"):
        head["Authorization"] = "Bearer " + os.environ["GITHUB_TOKEN"]
    ask = urllib.request.Request(f"https://api.github.com/repos/{repo}/releases?per_page=20", headers=head)
    with urllib.request.urlopen(ask, timeout=30) as r:
        found = json.load(r)
    # 和 GitHub 接口的写法一样，只留程序会用到的部分
    return [{
        "tag_name": r["tag_name"], "prerelease": r["prerelease"], "published_at": r["published_at"],
        "body": (r["body"] or "")[:3000],
        "assets": [{k: a[k] for k in ("name", "size", "digest", "browser_download_url")} for a in r["assets"] if USEFUL.search(a["name"])],
    } for r in found if not r["draft"]]

apps = pathlib.Path(__file__).parent.parent / "apps.txt"
lines = [l.split("|") for l in apps.read_text("utf-8").splitlines() if l and not l.startswith("#")]
repos = [l[1] for l in lines if not l[1].startswith("https:")] + ["Wonvy/ShibaWowo"]
with ThreadPoolExecutor(6) as pool:  # 任何一个失败就整体失败，保留上一份
    data = dict(zip(repos, pool.map(fetch, repos)))
sys.stdout.reconfigure(encoding="utf-8", newline="\n")
data["Wonvy/ShibaWow"] = data["Wonvy/ShibaWowo"]  # 改名前的版本（0.1.3 及以前）靠这个名字找自己的更新
json.dump({"time": int(time.time()), "repos": data}, sys.stdout, ensure_ascii=False, separators=(",", ":"))
