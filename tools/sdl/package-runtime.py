#!/usr/bin/env python3
"""Copy a verified source-built SDL runtime into a NEW package's executable folder.
Import copy_runtime() from other packaging scripts. Existing DLLs are never
silently inherited or replaced; exclude SDL3.dll when copying the runtime base.
"""
import argparse, hashlib, json, shutil, struct
from pathlib import Path

# The complete MIT header notice from the builder's pinned GameInput package.
GAMEINPUT_HEADER_LICENSE_SHA256 = 'fc5eaafe3199554a9a66f5163c269377c9f32ba7d08ba78ca9f140b827838a74'

def sha(path): return hashlib.sha256(path.read_bytes()).hexdigest()

def copy_runtime(source, destination):
    source=Path(source);destination=Path(destination)
    manifest=json.loads((source/'SDL3-build.json').read_text())
    dll=source/'SDL3.dll'
    data=dll.read_bytes()
    if len(data)<64 or data[:2]!=b'MZ':raise ValueError('Not a PE DLL')
    offset=struct.unpack_from('<I',data,60)[0]
    if offset+26>len(data) or data[offset:offset+4]!=b'PE\0\0' or struct.unpack_from('<H',data,offset+4)[0]!=0x8664:raise ValueError('SDL must be Windows x64')
    if manifest.get('format')!=1 or manifest.get('target')!='x86_64-pc-windows-msvc' or manifest.get('gameinput_sdk_api',0)<1:raise ValueError('Modern GameInput build manifest required')
    if not {'GameInput','WGI','HIDAPI'}.issubset(manifest.get('features',[])):raise ValueError('SDL build must preserve WGI and HIDAPI')
    if sha(dll)!=manifest.get('dll_sha256'):raise ValueError('SDL DLL hash does not match its build manifest')
    if b'LARP_SDL_GameInputSDKVersion\0' not in data:raise ValueError('Missing embedded SDK capability export')
    notice=source/'GameInput-header-LICENSE.txt'
    if not notice.is_file():raise ValueError('Missing runtime file: GameInput-header-LICENSE.txt')
    license_hash=sha(notice)
    if license_hash!=GAMEINPUT_HEADER_LICENSE_SHA256:raise ValueError('GameInput header license is incomplete or does not match the pinned SDK notice')
    if manifest.get('gameinput_header_license_sha256',license_hash)!=license_hash:raise ValueError('GameInput header license hash does not match its build manifest')
    files=['SDL3.dll','SDL3-build.json','SDL-LICENSE.txt','GameInput-header-LICENSE.txt']
    for name in files:
        if not (source/name).is_file():raise ValueError(f'Missing runtime file: {name}')
        if (destination/name).exists():raise ValueError(f'Output already contains {name}; do not inherit old SDL files')
    destination.mkdir(parents=True,exist_ok=True)
    for name in files:shutil.copy2(source/name,destination/name)
    assert sha(destination/'SDL3.dll')==manifest['dll_sha256']
    return manifest

if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--sdl-dir',type=Path,required=True)
    p.add_argument('--destination',type=Path,required=True)
    args=p.parse_args()
    result=copy_runtime(args.sdl_dir,args.destination)
    print(f"Packaged SDL {result['sdl_version']} / GameInput SDK API {result['gameinput_sdk_api']}: {result['dll_sha256']}")
