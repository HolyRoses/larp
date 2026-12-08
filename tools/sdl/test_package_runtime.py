"""Focused checks: stale DLLs and unverifiable runtime metadata cannot be packaged."""
import hashlib,importlib.util,json,struct,tempfile,unittest
from pathlib import Path
spec=importlib.util.spec_from_file_location('runtime',Path(__file__).with_name('package-runtime.py'))
runtime=importlib.util.module_from_spec(spec);spec.loader.exec_module(runtime)
class Packaging(unittest.TestCase):
 def test_rejects_changed_dll_missing_sdk_or_backends_and_existing_destination(self):
  with tempfile.TemporaryDirectory() as tmp:
   root=Path(tmp);src=root/'sdl';src.mkdir();dest=root/'bin'
   dll=bytearray(160);dll[:2]=b'MZ';struct.pack_into('<I',dll,60,64);dll[64:68]=b'PE\0\0';struct.pack_into('<H',dll,68,0x8664);dll+=b'LARP_SDL_GameInputSDKVersion\0'
   (src/'SDL3.dll').write_bytes(dll);(src/'SDL-LICENSE.txt').write_text('fixture')
   valid={'format':1,'sdl_version':'fixture','target':'x86_64-pc-windows-msvc','gameinput_sdk_api':3,'features':['GameInput','WGI','HIDAPI'],'dll_sha256':hashlib.sha256(dll).hexdigest()}
   for change in [{'dll_sha256':'wrong'},{'gameinput_sdk_api':0},{'features':['GameInput']},{'target':'x86'}]:
    (src/'SDL3-build.json').write_text(json.dumps(valid|change))
    with self.assertRaises(ValueError):runtime.copy_runtime(src,dest)
    self.assertFalse(dest.exists())
   (src/'SDL3-build.json').write_text(json.dumps(valid))
   runtime.copy_runtime(src,dest)
   self.assertEqual((dest/'SDL3.dll').read_bytes(),dll)
   with self.assertRaises(ValueError):runtime.copy_runtime(src,dest)
if __name__=='__main__':unittest.main()
