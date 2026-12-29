"""Independent TTW profile comparison, reading BSA directory offsets and Z strings."""
from pathlib import Path
from collections import defaultdict
import argparse, os, struct, subprocess

def string(b):
    try:
        return b.decode("utf8")
    except UnicodeDecodeError:
        return b.decode("cp1252")

def members(file):
    with file.open("rb") as h:
        magic,ver,pos,flags,dirs,count,_,names,_ = struct.unpack("<4s8I",h.read(36))
        assert magic == b"BSA\0" and ver in (103,104,105) and flags&3==3
        h.seek(pos)
        fmt = "<QII" if ver!=105 else "<QIIQ"
        table = list(struct.iter_unpack(fmt,h.read(struct.calcsize(fmt)*dirs)))
        parents=[]
        for record in table:
            # The TTW invalidation placeholder has a non-standard root offset.
            if file.name.lower()!="fallout - invalidation.bsa":
                h.seek(record[-1]-names)
            length = h.read(1)[0]
            parent=string(h.read(length).rstrip(b"\0"))
            parents.extend([parent]*record[1])
            h.seek(16*record[1],1)
        assert len(parents)==count
        names=h.read(names).split(b"\0")
        assert not any(names[count:])
        for folder, name in zip(parents,names):
            yield ((folder+"\\" if folder else "")+string(name)).replace("/","\\").lower()

def lines(p):
    return [s.strip() for s in p.read_text("utf-8-sig").splitlines()
            if s.strip() and not s.strip().startswith("#")]

def verify(args):
    profile=args.instance/"profiles"/args.profile
    mods=[s[1:] for s in lines(profile/"modlist.txt") if s.startswith("+")]
    roots=[("Data",args.data)]+[(m,args.instance/"mods"/m) for m in reversed(mods)]+[("Overwrite",args.instance/"overwrite")]
    expected=defaultdict(list)
    archives={}
    for i,(origin,base) in enumerate(roots):
        for path,dirs,files in os.walk(base):
            folder=Path(path)
            if folder==base:
                dirs[:]=[s for s in dirs if s.lower()!="fomod"]
            for name in files:
                rel=str((folder/name).relative_to(base)).lower()
                if rel in {"meta.ini","readme.txt"}:continue
                expected[rel].append(("loose",str(i),origin,"",""))
                if folder==base and name.lower().endswith((".bsa",".ba2")):
                    archives[name.lower()]=(i,origin,folder/name)
    plugins=[Path(s).stem.lower() for s in lines(profile/"loadorder.txt")]
    active=[]
    for rank,s in enumerate(lines(profile/"archives.txt")):
        name=s.lower()
        order=max((i for i,stem in enumerate(plugins) if name.startswith((stem+".",stem+" - "))),default=-1)
        active.append((order if order!=-1 else 2**32-1,rank,name,order))
    for _,_,name,order in sorted(active,reverse=True):
        i,origin,archive=archives[name]
        for key in set(members(archive)):
            expected[key].insert(0,("archive",str(i),origin,archive.name,str(order)))
    cmd=[args.exe,args.instance,args.profile,args.data,"--cache-dir",args.cache,"--threads","24","--archives","--dump"]
    n=0
    with subprocess.Popen(cmd,stdout=subprocess.PIPE,text=True,encoding="utf-8") as p:
        try:
            next(p.stdout)
            for key,chain in sorted(expected.items()):
                for j,(kind,priority,origin,archive,order) in enumerate(chain):
                    want=(kind,key,priority,origin,archive,order,str(int(j+1==len(chain))))
                    got=tuple(p.stdout.readline().rstrip("\n").split("\t"))
                    if got!=want:raise ValueError((want,got))
                    n+=1
            if p.stdout.readline() or p.wait():raise ValueError("extra rows or failed process")
        except BaseException:
            p.kill()
            raise
    print(args.profile, n, "provider rows and",len(expected),"winners matched")

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    for name in ("exe","instance","profile","data","cache"):
        parser.add_argument(name,type=Path if name!="profile" else str)
    verify(parser.parse_args())
