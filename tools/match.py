import json,re,sys,unicodedata,collections
sys.stdout.reconfigure(encoding="utf-8")
d=json.load(open("songs.json",encoding="utf-8"))["st"]
def key(s):
    s=unicodedata.normalize("NFKD",s.replace("ø","o").replace("đ","d").replace("ß","ss").replace("&","and").replace("$","s")); return re.sub(r"[^a-z0-9]","",s.lower())
def variants(t):
    v={key(t)}; b=re.sub(r"[\(\[].*?[\)\]]","",t); v.add(key(b)); v.add(key(re.sub(r"[\(\)\[\]]","",t)))
    v.add(key(t.replace("&","")));  v.add(key(re.split(r"\s[/–-]\s",t)[0]))
    return {x for x in v if x}
game={}
sts=collections.OrderedDict(); cur=None
for l in open(sys.argv[1],encoding="utf-8"):
    m=re.match(r"== station (\d+) \((0x\w+)\) shown as '(.*)', (\d+)",l)
    if m: cur=m[3]; sts[m[2]]=[cur,[]]; continue
    m=re.match(r"(0x\w{8})  (.*)",l)
    if m: game.setdefault(key(m[2]),(m[2],set()))[1].add(m[1]); sts[list(sts)[-1]][1].append(key(m[2]))
wiki=collections.defaultdict(list)
for s,L in d.items():
    for t,a,y in L:
        for v in variants(t): wiki[v].append((t,a,y,s))
def ed(a,b):
    p=list(range(len(b)+1))
    for i,x in enumerate(a):
        c=[i+1]
        for j,y in enumerate(b): c.append(min(p[j]+(x!=y),p[j+1]+1,c[-1]+1))
        p=c
    return p[-1]
sk=lambda k: re.sub(r"[aeiou]","",k)
out={};bad=[]
for k,(n,ids) in game.items():
    if k in wiki: out[k]=("=",wiki[k]);continue
    c=[(ed(k,w),w) for w in wiki if abs(len(w)-len(k))<=2 and len(k)>=6]
    c=[x for x in c if x[0]<=(2 if len(k)>=12 else 1)]
    if c: out[k]=("~",wiki[min(c)[1]]);continue
    c=[w for w in wiki if min(len(w),len(k))>=6 and (w.startswith(k) or k.startswith(w))]
    if c: out[k]=("<",wiki[max(c,key=len)]);continue
    c=[w for w in wiki if len(sk(k))>=5 and sk(w)==sk(k)]
    if c: out[k]=("sk",wiki[c[0]]);continue
    c=[w for w in wiki if min(len(w),len(k))>=7 and (w in k or k in w)]
    if c: out[k]=("in",wiki[max(c,key=len)]);continue
    bad.append((n,sorted(ids)[0]))
if __name__=="__main__":
    print(len(game),"game names;",collections.Counter(v[0] for v in out.values()),"unmatched",len(bad))
    for t in("~","<","sk","in"): print(t,[ (game[k][0],v[1][0][0],v[1][0][1][:20]) for k,v in out.items() if v[0]==t])
    print("UNMATCHED",[b[0] for b in bad])
    used={x[:2] for v in out.values() for x in map(tuple,v[1])}
    print("WIKI NOT USED",[(t,a[:22],s) for s,L in d.items() for t,a,y in L if (t,a) not in used])
    multi=[(game[k][0],[(x[0],x[1]) for x in v[1]]) for k,v in out.items() if len({x[1] for x in v[1]})>1]
    print("SAME TITLE",multi)
