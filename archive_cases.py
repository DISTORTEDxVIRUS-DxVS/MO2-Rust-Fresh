"""End-to-end tests on generated name tables in temporary, disposable profiles."""
import struct
import subprocess
import sys
import unittest
import tempfile
from pathlib import Path

EXE=Path(sys.argv.pop(1)).resolve()
KEY="textures\\shared.dds"

def bsa(name=KEY,version=104):
    directory,leaf=name.rsplit("\\",1)
    folder=directory.encode()+b"\0"
    leaf=leaf.encode()+b"\0"
    hdr=struct.pack("<4s8I",b"BSA\0",version,36,3,1,1,len(folder),len(leaf),2)
    offset=36+(24 if version==105 else 16)+len(leaf)
    record=struct.pack("<QI4xQ" if version==105 else "<QII",0,1,offset)
    block=bytes([len(folder)])+folder
    return hdr+record+block+struct.pack("<QII",0,4,offset+len(block)+16)+leaf+b"TEST"

def ba2(name=KEY,version=1,kind=b"GNRL"):
    extra=bytes({2:8,3:12}.get(version,0))
    dx=kind==b"DX10"
    offset=24+len(extra)+(48 if dx else 36)
    header=struct.pack("<4sI4sIQ",b"BTDX",version,kind,1,offset+4)+extra
    record=struct.pack("<I4sIBBH",0,b"dds\0",0,0,1,24 if dx else 16)
    if dx:record+=struct.pack("<HHBBH",1,1,1,28,0)
    chunk=struct.pack("<QII",offset,0,4)+(bytes(4) if dx else b"")+struct.pack("<I",0xbaadf00d)
    return header+record+chunk+b"TEST"+struct.pack("<H",len(name.encode()))+name.encode()

class Cases(unittest.TestCase):
    def setUp(self):
        td=tempfile.TemporaryDirectory()
        self.addCleanup(td.cleanup)
        self.root=Path(td.name)
        self.mo=self.root/"MO"
        self.p=self.mo/"profiles/Test"
        self.data=self.root/"Data"
        self.cache=self.root/"cache"
        self.a=self.mo/"mods/A"
        self.b=self.mo/"mods/B"
        for folder in [self.p,self.data,self.cache,self.a,self.b,self.mo/"overwrite/textures"]:
            folder.mkdir(parents=True)
        (self.a/"Alpha.bsa").write_bytes(bsa())
        self.ba=self.b/"Beta - Main.ba2"
        self.ba.write_bytes(ba2("Textures/Shared.dds"))
        (self.p/"modlist.txt").write_text("+A\n+B")
        (self.p/"archives.txt").write_text("ALPHA.bsa\nBeta - Main.ba2")
        (self.p/"loadorder.txt").write_text("Alpha.esm\nBeta.esp")

    def check(self,*args,fail=False):
        p=subprocess.run([EXE,self.mo,"Test",self.data,"--cache-dir",self.cache,*args],
                         capture_output=True,encoding="utf8",timeout=30)
        self.assertEqual(p.returncode!=0,fail,p.stderr)
        self.log=p.stderr
        return p.stdout.strip().splitlines()[1:]

    def find(self):
        return self.check("--archives","--find","TEXTURES/shared.dds")

    def test_priority_reorder_and_loose_fallback(self):
        rows=self.find()
        self.assertIn("Beta - Main.ba2\t1\t1",rows[-1])
        self.assertIn("2 parsed",self.log)
        self.assertEqual(rows,self.find())
        self.assertIn("conflicts reused",self.log)
        (self.p/"loadorder.txt").write_text("Beta.esp\nAlpha.esm")
        self.assertIn("Alpha.bsa\t1\t1",self.find()[-1])
        self.assertIn("0 parsed",self.log)
        target=self.mo/"overwrite"/KEY
        target.write_bytes(b"loose")
        self.assertIn("Overwrite",self.find()[-1])
        target.unlink()
        self.assertIn("Alpha.bsa",self.find()[-1])

    def test_membership_and_shadowed_container(self):
        (self.p/"archives.txt").write_text("Alpha.bsa")
        self.assertEqual(len(self.find()),1)
        self.assertEqual(len(self.check("--all-archives","--find",KEY)),2)
        shadow=self.mo/"overwrite/Alpha.bsa"
        shadow.write_bytes(bsa("textures\\different.dds"))
        self.check("--archives","--find",KEY,fail=True)
        self.assertIn("absent",self.log)
        self.assertIn("Overwrite",self.check("--archives","--find","textures/different.dds")[-1])
        shadow.unlink()
        self.assertIn("Alpha.bsa",self.find()[-1])

    def test_selective_reparse_and_cache_damage(self):
        self.find()
        self.ba.write_bytes(ba2("textures/new-name.dds"))
        self.assertEqual(len(self.find()),1)
        self.assertIn("1 reused | 1 parsed",self.log)
        db=next(self.cache.glob("*.archives"))
        data=bytearray(db.read_bytes())
        data[-1]^=1
        db.write_bytes(data)
        self.find()
        self.assertIn("invalid archive cache rebuilt",self.log)
        self.assertIn("2 parsed",self.log)

    def test_fail_closed_without_overwriting(self):
        self.find()
        db=next(self.cache.glob("*.archives"))
        old=db.read_bytes()
        for broken in [b"bad",ba2("../outside"),ba2("C:/tmp"),ba2()[:-3],ba2(kind=b"XXXX"),
                       ba2()[:16]+bytes(8)+ba2()[24:],bsa()[:50]]:
            self.ba.write_bytes(broken)
            self.check("--archives","--rebuild",fail=True)
            self.assertEqual(db.read_bytes(),old)
        self.ba.unlink()
        self.check("--archives",fail=True)
        self.assertEqual(db.read_bytes(),old)

    def test_versions(self):
        for version in (103,104,105):
            (self.a/"Alpha.bsa").write_bytes(bsa(version=version))
            self.assertEqual(len(self.check("--archives","--rebuild","--find",KEY)),2)
        for version in (1,2,3,7,8):
            for kind in (b"GNRL",b"DX10"):
                self.ba.write_bytes(ba2(version=version,kind=kind))
                self.assertEqual(len(self.check("--archives","--rebuild","--find",KEY)),2)

    def test_tied_and_unmatched_order(self):
        (self.p/"loadorder.txt").write_text("Beta.esp")
        self.assertIn("Alpha.bsa\t-1\t1",self.find()[-1])
        (self.p/"loadorder.txt").write_text("")
        self.assertIn("Beta - Main.ba2\t-1\t1",self.find()[-1])
        (self.p/"archives.txt").write_text("Beta - Main.ba2\nAlpha.bsa")
        self.assertIn("Alpha.bsa\t-1\t1",self.find()[-1])
        self.assertIn("0 parsed",self.log)

if __name__=="__main__":
    unittest.main(verbosity=2)
