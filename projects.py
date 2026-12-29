from pathlib import Path
import xml.etree.ElementTree as ET
import sys
root=Path(__file__).resolve().parent.parent/'usvfs'
with open(sys.argv[1],"w",encoding="utf8") as dst:
 for target in ("asmjit","udis86","shared","thooklib","tinjectlib","usvfs_helper","usvfs_dll"):
  files=[]
  for tag in ET.parse(root/'vsbuild'/f'{target}.vcxproj').iter():
   if tag.tag.split("}")[-1] not in ("ClCompile","ResourceCompile") or "Include" not in tag.attrib:continue
   file=(root/'vsbuild'/tag.attrib['Include']).resolve()
   assert file.is_relative_to(root) and file.is_file(),file
   if file.name=='pch.cpp':continue
   files.append('"'+file.as_posix()+'"')
  dst.write('set('+target+'_sources '+' '.join(files)+')\n')
