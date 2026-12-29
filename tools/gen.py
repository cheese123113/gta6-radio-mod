import re,unicodedata,io,sys
sys.stdout.reconfigure(encoding="utf-8")
raw=open("raw.txt",encoding="utf-8").read()
def clean(s):
    s=re.sub(r"<ref[^>]*/>|<ref.*?</ref>|<!--.*?-->","",s,flags=re.S)
    s=re.sub(r"\{\{nd\}\}","–",s)
    s=re.sub(r"\{\{(?:Note|Ref|Refn|Cite)[^{}]*\}\}","",s)
    s=re.sub(r"\{\{(?:WP|URL|w)\|([^{}|]*)\|([^{}]*)\}\}",r"\2",s,flags=re.I)
    s=re.sub(r"\{\{(?:WP|w)\|([^{}|]*)\}\}",r"\1",s,flags=re.I)
    s=re.sub(r"\[\[(?:[^\]|]*\|)?([^\]]*)\]\]",r"\1",s)
    s=re.sub(r"\{\{[^{}]*\}\}","",s)
    s=s.replace("''","").replace("&amp;","&").replace("&nbsp;"," ")
    return re.sub(r"\s+"," ",s).strip()
def key(s):
    s=unicodedata.normalize("NFKD",s); return re.sub(r"[^a-z0-9]","",s.lower())
songre=re.compile(r'^(.*?)\s*[–—-]\s*["“](.+)["”]\s*(?:\(([^()]*)\))?')
songre2=re.compile(r'^(.*?)\s+[–—]\s+(.+?)\s*\((\d{4})\)')
st={}; blurb={}; cur=None; miss=[]
for line in raw.splitlines():
    m=re.match(r"^(={2,4})([^=]+)\1\s*$",line.strip())
    if m:
        lvl=len(m[1]); n=clean(m[2])
        if lvl==2: sect=n; cur=None
        elif lvl==3:
            cur=n if sect in("Radio Stations","On-Demand") else None
            if cur: st[cur]=[]
        continue
    if cur is None: continue
    if line.startswith("*") and not line.startswith("**"):
        t=clean(line.lstrip("* "))
        m=songre.match(t) or songre2.match(t)
        if m: st[cur].append((m[2].strip(' "'),m[1].strip(),(re.findall(r"\d{4}",m[3] or "") or ["0"])[-1]))
        else: miss.append((cur,t))
    elif cur not in blurb and line and line[0] not in "{[|=<*}" : blurb[cur]=clean(line)
for k,v in st.items(): print(f"{k}: {len(v)} | {blurb.get(k,'')[:230]}")
print("MISS",len(miss)); [print("  ",m) for m in miss[:30]]
import json; json.dump({"st":st,"blurb":blurb},open("songs.json","w",encoding="utf-8"),ensure_ascii=False)
