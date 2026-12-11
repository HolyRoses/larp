#!/usr/bin/env python3
"""Build verified Windows x64 SDL with modern GameInput, preserving WGI/HIDAPI.
Requires CMake and a C++ toolchain: VS 2022+ on Windows, or clang-cl/lld + an
existing cargo-xwin SDK on macOS/Linux. Downloads only pinned SDL/SDK sources.
"""
import argparse, hashlib, json, os, platform, shutil, struct, subprocess, tarfile, tempfile, urllib.request, zipfile
from pathlib import Path

SDL_COMMIT = 'f00dc919ca35b9756316e86c4777392de442f9b2'
ASSETS = {
 'sdl-source.tar.gz': ('https://api.github.com/repos/libsdl-org/SDL/tarball/'+SDL_COMMIT, '469699668ae5ca3ea912248532d13beb5457045be2d92838fca02f48e97e08ab'),
 'gameinput.nupkg': ('https://api.nuget.org/v3-flatcontainer/microsoft.gameinput/3.5.283/microsoft.gameinput.3.5.283.nupkg', 'b5988cb8ff9d7009b6ddf6ad4e3ff87e91b00cc17ffcd5d628dabc21c208f100'),
}

# Full leading MIT notice in native/include/GameInput.h from the pinned package.
GAMEINPUT_HEADER_LICENSE_SHA256 = 'fc5eaafe3199554a9a66f5163c269377c9f32ba7d08ba78ca9f140b827838a74'

def gameinput_header_license(header):
    """Keep the entire pinned MIT notice, without depending on a header guard."""
    end = 0
    for line in header.splitlines(keepends=True):
        if line.strip() and not line.startswith(b'//'):
            break
        end += len(line)
    notice = header[:end]
    if hashlib.sha256(notice).hexdigest() != GAMEINPUT_HEADER_LICENSE_SHA256:
        raise RuntimeError('Pinned GameInput header is missing its complete MIT license notice')
    return notice

def sha(p): return hashlib.sha256(Path(p).read_bytes()).hexdigest()

def asset(work, name, url, digest, offline):
    """Accept only hash-verified cache entries; failed downloads never become cache."""
    path = work / name
    if not path.exists():
        recovery = f'preseed {path} with SHA-256 {digest} from {url}, then retry with --offline'
        if offline:
            raise RuntimeError(f'Offline source archive missing: {recovery}')
        partial = None
        try:
            print('Downloading', url, flush=True)
            with urllib.request.urlopen(urllib.request.Request(url, headers={'User-Agent': 'larp-sdl-source-builder'}), timeout=90) as response:
                with tempfile.NamedTemporaryFile(dir=work, prefix=name + '.', delete=False) as target:
                    partial = Path(target.name)
                    shutil.copyfileobj(response, target)
            if sha(partial) != digest:
                raise RuntimeError(f'Checksum mismatch: {url}')
            partial.replace(path)
        except OSError as error:
            raise RuntimeError(f'Cannot download {name}: {error}. Check network access or {recovery}') from error
        finally:
            if partial is not None:
                partial.unlink(missing_ok=True)
    if sha(path) != digest:
        raise RuntimeError(f'Checksum mismatch: {path}; remove it and supply the pinned archive')
    return path

def run(args, log, env=None):
    print('Running:', ' '.join(map(str,args)), flush=True)
    with log.open('w') as output:
        result = subprocess.run(list(map(str,args)),stdout=output,stderr=subprocess.STDOUT,env=env)
    if result.returncode: raise RuntimeError(f'Command failed ({result.returncode}); see {log}')

def pe_x64(p):
    data=p.read_bytes(); offset=struct.unpack_from('<I',data,60)[0]
    if data[:2]!=b'MZ' or data[offset:offset+4]!=b'PE\0\0' or struct.unpack_from('<H',data,offset+4)[0]!=0x8664:
        raise RuntimeError('Output is not a Windows x64 PE DLL')

def build(args):
    work=args.work.resolve();work.mkdir(parents=True,exist_ok=True)
    out=args.output.resolve()
    if out.exists(): raise RuntimeError(f'Output already exists; choose a new folder: {out}')
    for name,(url,digest) in ASSETS.items():
        asset(work, name, url, digest, args.offline)
    source=work/'source'
    if source.exists(): raise RuntimeError('Use a fresh work directory (source already exists)')
    unpack=work/'unpack';unpack.mkdir()
    with tarfile.open(work/'sdl-source.tar.gz') as archive:
        archive.extractall(unpack,filter='data')
    roots=list(unpack.iterdir())
    if len(roots)!=1: raise RuntimeError('Unexpected SDL source archive layout')
    roots[0].rename(source)
    sdk=work/'gameinput-include';sdk.mkdir()
    with zipfile.ZipFile(work/'gameinput.nupkg') as archive:
        # Only the public modern header is needed. Do not extract an installer
        # or gameinput.dll, and never install/alter the Windows runtime here.
        header=archive.read('native/include/GameInput.h')
        notice=gameinput_header_license(header)
        (sdk/'gameinput.h').write_bytes(header)
        (work/'GameInput-header-LICENSE.txt').write_bytes(notice)
    # CMake's upstream C probe cannot accept the modern C++-only SDK header.
    # Force header detection only in conjunction with the C++ compile assertion
    # below; an old/missing header must fail the build rather than produce v0.
    marker=source/'larp_gameinput_build.cpp'
    marker.write_text('''// Local addition: report the SDK used to build this SDL DLL.\n#include <windows.h>\n#include <gameinput.h>\nstatic_assert(GAMEINPUT_API_VERSION == 3, "Expected pinned GameInput v3 headers");\nextern "C" __declspec(dllexport) unsigned int LARP_SDL_GameInputSDKVersion(void) { return GAMEINPUT_API_VERSION; }\n''')
    cmake=source/'CMakeLists.txt'
    cmake.write_text(cmake.read_text()+'''
# Local GameInput source-builder validation/metadata; no controller logic changes.
enable_language(CXX)
include(CheckCXXSourceCompiles)
check_cxx_source_compiles("#include <windows.h>\\n#include <gameinput.h>\\nstatic_assert(GAMEINPUT_API_VERSION == 3, \\\"modern SDK required\\\");\\nint main(){return 0;}" LARP_MODERN_GAMEINPUT_HEADER)
if(NOT LARP_MODERN_GAMEINPUT_HEADER)
  message(FATAL_ERROR "Modern GameInput SDK C++ check failed")
endif()
if(NOT SDL_JOYSTICK_GAMEINPUT OR NOT SDL_JOYSTICK_WGI OR NOT SDL_JOYSTICK_HIDAPI)
  message(FATAL_ERROR "GameInput, WGI and HIDAPI must all be built")
endif()
target_sources(SDL3-shared PRIVATE "${CMAKE_CURRENT_SOURCE_DIR}/larp_gameinput_build.cpp")
''')
    builddir=work/'build'
    command=['cmake','-S',source,'-B',builddir,'-DCMAKE_BUILD_TYPE=Release','-DSDL_SHARED=ON','-DSDL_STATIC=OFF','-DSDL_TESTS=OFF','-DSDL_TEST_LIBRARY=OFF','-DSDL_EXAMPLES=OFF','-DSDL_INSTALL=OFF','-DSDL_HIDAPI=ON','-DSDL_HIDAPI_JOYSTICK=ON','-DHAVE_GAMEINPUT_H=ON']
    env=os.environ.copy()
    if platform.system()=='Windows':
        command+=['-G','Visual Studio 17 2022','-A','x64','-DCMAKE_C_FLAGS=/I"'+str(sdk)+'"','-DCMAKE_CXX_FLAGS=/I"'+str(sdk)+'"']
    else:
        if args.xwin is None: raise RuntimeError('--xwin must name the existing cargo-xwin SDK root')
        xwin=args.xwin.resolve();llvm=args.llvm.resolve();lld=args.lld.resolve()
        includes=[sdk,xwin/'crt/include',xwin/'sdk/include/ucrt',xwin/'sdk/include/shared',xwin/'sdk/include/um',xwin/'sdk/include/winrt',xwin/'sdk/include/cppwinrt']
        flags=' '.join('/imsvc"'+str(p)+'"' for p in includes)
        rcflags=' '.join('/I"'+str(p)+'"' for p in includes)
        libs=' '.join('/libpath:"'+str(p)+'"' for p in [xwin/'crt/lib/x86_64',xwin/'sdk/lib/um/x86_64',xwin/'sdk/lib/ucrt/x86_64'])
        toolchain=work/'windows-clang.cmake'
        toolchain.write_text(f'''set(CMAKE_SYSTEM_NAME Windows)\nset(CMAKE_SYSTEM_PROCESSOR AMD64)\nset(CMAKE_C_COMPILER "{llvm}/clang-cl")\nset(CMAKE_CXX_COMPILER "{llvm}/clang-cl")\nset(CMAKE_C_COMPILER_TARGET x86_64-pc-windows-msvc)\nset(CMAKE_CXX_COMPILER_TARGET x86_64-pc-windows-msvc)\nset(CMAKE_LINKER "{lld}/lld-link")\nset(CMAKE_AR "{llvm}/llvm-lib")\nset(CMAKE_RC_COMPILER "{llvm}/llvm-rc")\nset(CMAKE_MT "{llvm}/llvm-mt")\nset(CMAKE_RC_FLAGS_INIT [==[{rcflags}]==])\nset(CMAKE_C_FLAGS_INIT [==[{flags}]==])\nset(CMAKE_CXX_FLAGS_INIT [==[{flags}]==])\nset(CMAKE_EXE_LINKER_FLAGS_INIT [==[{libs}]==])\nset(CMAKE_SHARED_LINKER_FLAGS_INIT [==[{libs}]==])\nset(CMAKE_TRY_COMPILE_TARGET_TYPE STATIC_LIBRARY)\n''')
        env['PATH']=str(llvm)+os.pathsep+str(lld)+os.pathsep+env['PATH']
        command+=['-G','Unix Makefiles','-DCMAKE_TOOLCHAIN_FILE='+str(toolchain)]
    run(command,work/'configure.log',env)
    run(['cmake','--build',builddir,'--config','Release','--target','SDL3-shared','--parallel',args.jobs],work/'build.log',env)
    candidates=list(builddir.rglob('SDL3.dll'))
    if len(candidates)!=1: raise RuntimeError('Expected exactly one SDL3.dll')
    dll=candidates[0];pe_x64(dll)
    out.mkdir(parents=True)
    shutil.copy2(dll,out/'SDL3.dll');shutil.copy2(source/'LICENSE.txt',out/'SDL-LICENSE.txt')
    shutil.copy2(work/'GameInput-header-LICENSE.txt',out/'GameInput-header-LICENSE.txt')
    manifest={'format':1,'sdl_version':'3.4.20','sdl_commit':SDL_COMMIT,'gameinput_package':'Microsoft.GameInput 3.5.283','gameinput_sdk_api':3,'gameinput_header_license_source':'Microsoft.GameInput 3.5.283:native/include/GameInput.h','gameinput_header_license_sha256':GAMEINPUT_HEADER_LICENSE_SHA256,'target':'x86_64-pc-windows-msvc','dll_sha256':sha(dll),'features':['GameInput','WGI','HIDAPI'],'assets':{name:{'url':url,'sha256':digest} for name,(url,digest) in ASSETS.items()},'local_changes':['Modern C++ header validation','Export LARP_SDL_GameInputSDKVersion; no SDL controller logic changes'],'configure_command':list(map(str,command))}
    (out/'SDL3-build.json').write_text(json.dumps(manifest,indent=2)+'\n')
    print('Built:',out,flush=True)

if __name__=='__main__':
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--work',type=Path,required=True)
    parser.add_argument('--output',type=Path,required=True)
    parser.add_argument('--xwin',type=Path)
    parser.add_argument('--llvm',type=Path,default=Path('/opt/homebrew/opt/llvm/bin'))
    parser.add_argument('--lld',type=Path,default=Path('/opt/homebrew/opt/lld/bin'))
    parser.add_argument('--offline', action='store_true', help='Use only verified archives already present in --work')
    parser.add_argument('--jobs',default='6')
    build(parser.parse_args())
