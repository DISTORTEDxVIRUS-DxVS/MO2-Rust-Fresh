from pathlib import Path
import re, sys, subprocess as sp
root=Path(sys.argv[1])
for rel in ['uibase','usvfs_x64','dlls/archive','dlls/libbsarch']:
    dll=root/(rel+'.dll')
    raw=sp.check_output(['dumpbin','/exports',dll]).decode(errors='replace')
    names=re.findall(r'^\s*\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+(\S+)',raw,re.M)
    assert names
    print(rel,len(names))
    Path(dll.stem+'.def').write_text('LIBRARY '+dll.name+'\nEXPORTS\n'+'\n'.join(names)+'\n')
    sp.check_call(['lib.exe','/nologo','/machine:x64','/def:'+dll.stem+'.def','/out:'+dll.stem+'.lib'])
