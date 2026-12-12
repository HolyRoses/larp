# Frame generation: built-in generators, MFG Unlocker and OptiScaler

larp generates frames itself (F10 → **Frame generation** and **Frame generator**). This page covers the built-in generators, **MFG Unlocker** with Streamline DLSS frame generation, and **OptiScaler** with XeSS frame generation on RTX 20/30 cards.

The OptiScaler + MFG Unlocker method for larp was worked out and tested by **maraciuca** and **ProcyonVan** (Fluxer thread *Frame Generation Method | MFG Unlocker & Optiscaler*, pack: [chelugrasu/larpcity_mfg](https://github.com/chelugrasu/larpcity_mfg)). Thank you both.

larp ships none of these third-party files, and their licences do not let us: NVIDIA's DLSS and Streamline binaries, Intel's XeSS binaries and MFG Unlocker (which carries program data derived from Intel's XeSS SDK) each come from their own source under their own terms. Get each from the place named below.

> **Before using DLSS frame generation on Windows: enable Hardware-accelerated GPU Scheduling (HAGS), then restart the PC.** In Windows Settings, open **System → Display → Graphics → Default graphics settings** (or **Advanced graphics settings**, depending on the Windows version). Turn on **Hardware-accelerated GPU scheduling**. Restarting only the game does not apply this Windows change. This requirement also applies when using MFG Unlocker or OptiScaler through Streamline's DLSS-G integration; it is not a requirement for larp's built-in FSR or MVFG generators.

NVIDIA lists HAGS in [Streamline's DLSS-G requirements](https://github.com/NVIDIA-RTX/Streamline/blob/main/docs/ProgrammingGuideDLSS_G.md#10-requirements). Without it, Streamline reports `OS hardware scheduling disabled`; installing the DLLs or enabling the unlocker does not bypass that requirement.

## 1. What works without adding anything

| Card | Frame generator | Multiplier |
|---|---|---|
| RTX 50 | DLSS | 2x–6x |
| RTX 40 | DLSS | 2x; 3x–6x with F10 → Frames → **MFG Unlocker** on (under *Compatibility mods*) (built in, no extra file; needs DLSS-G 310.1 or newer) |
| RTX 20/30, GTX | FSR, or MVFG | FSR 2x; MVFG up to 6x |
| AMD, Intel | FSR, or MVFG | FSR 2x; MVFG up to 6x |

Without an external unlocker, DLSS frame generation needs an RTX 40 or newer. On RTX 20/30 cards, larp uses FSR when no generator is named and DLSS frame generation cannot run.

## 2. RTX 20/30: MFG Unlocker + Streamline DLSS frame generation

[MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) provides a DLSS frame-generation route for RTX 20/30 cards through Streamline. **OptiScaler is not required for this route.** Compatibility depends on the unlocker, NVIDIA runtime and integration; see its [compatibility guide](https://github.com/dashdogy/MFG-Unlocker/blob/main/docs/compatibility.md). Start at 2x rather than assuming every multiplier works.

### Setup

1. Enable **HAGS** and **restart Windows**, as described above.
2. Close larp. Put a single copy of `MFGUnlocker.dll` in **`Larp\bin\mfg\`**. larp loads it directly from there; no proxy rename is needed.
3. Install NVIDIA's signed production Streamline DLLs from the [Streamline release](https://github.com/NVIDIA-RTX/Streamline/releases) in **`Larp\bin\streamline\`**: `sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll` and `sl.pcl.dll`. Keep the matching `nvngx_dlssg.dll` model in **`Larp\bin\dlss\`**. Keep the accompanying licence and notice files.
4. Start larp with no `LARP_FG_BACKEND` override. When larp finds the external unlocker and Streamline's files, it picks Streamline automatically. An explicit `LARP_FG_BACKEND=ngx` prevents that choice.
5. In F10, select **Upscaler: DLSS**, **Frame generator: DLSS**, **Frame generation: 2x**, and enable **Reflex**. Load a save; the main menu and loading screens do not establish that frames are being generated.

The unlocker's optional RTX 4090 name override exposes options hidden by some games. It does not replace Streamline initialization or the HAGS requirement.

### Verify actual generation

Check `logs\play.log` and `logs\play.log.err`, not just an available option or a loaded DLL:

- `Streamline: DLSS Frame Generation is supported on this GPU`, followed by the device-proxy and swap-chain-proxy messages, confirms Streamline initialization.
- `Streamline: DLSS Frame Generation switched` with `on=true`, `times=2` and `result="ok"` confirms the request was accepted. Also check the unlocker's `RTXMFG-Universal.status.json` beside `larp.exe`: `activeFrameGeneration="dlss"`, `appliedFrameGenerationOn=true`, increasing `ampereSubmittedBatches`, and no failed batches establish that generation is running.
- `FSR frame generation: context made` means the FSR generator initialized instead. With **Frame generator: Default**, larp can fall back after a DLSS failure.

Verified configuration: RTX 3080, Windows 11, driver 621.47, MFG Unlocker 1.7.2.19, Streamline 2.14.16 and DLSS-G 310.9.16, generating at 2x without OptiScaler. Other RTX 20/30 cards and higher multipliers need separate verification.

## 3. RTX 20/30: OptiScaler + MFG Unlocker (2x–6x)

How it works: larp gives DLSS frame generation's inputs (depth, motion vectors, camera) to NVIDIA Streamline. OptiScaler answers in DLSS-G's place and makes the frames with Intel's XeSS frame generation (XeFG), which runs on any DirectX 12 card. MFG Unlocker raises XeFG from 2x to multi-frame on non-Intel cards.

Needs: Windows 11 (Windows 10 is untested), an NVIDIA RTX card, a recent driver, larp started once, and DLSS as the upscaler.

The file list below is the pack's, traced back to each file's own release (the pack's DLLs are byte-identical to OptiScaler 0.9.5 and MFG Unlocker 1.7.3). The pack's users report it working on v1.2.6 and v1.3.0 with RTX 2070, 2080, 3070 and 3080 at 1080p.

### Files, and where each comes from

Close the game first. Everything goes into `Larp\bin\` (the folder of `larp.exe`).

1. **OptiScaler 0.9.5 or newer** — <https://github.com/optiscaler/OptiScaler/releases> (GPL-3.0). Copy the archive's contents into `Larp\bin\` (its DLLs, `OptiScaler.ini`, the `D3D12_Optiscaler\` and `Licenses\` folders), then rename `OptiScaler.dll` to **`dxgi.dll`**. The files this setup uses are `dxgi.dll`, `OptiScaler.ini`, and Intel's `libxess_fg.dll` and `libxell.dll`. You do not need its setup script.
2. **MFG Unlocker 1.7.3 or newer** — <https://github.com/dashdogy/MFG-Unlocker/releases>. Copy `MFGUnlocker.dll`, renamed to **`winmm.dll`**. It is unsigned; security software may ask about it.
3. **NVIDIA Streamline 2.14 or newer** — <https://github.com/NVIDIA-RTX/Streamline/releases>. Into **`Larp\bin\streamline\`**: `sl.interposer.dll`, `sl.common.dll`, `sl.dlss_g.dll`, `sl.reflex.dll`, `sl.pcl.dll` (NVIDIA's signed production DLLs; larp checks the signature). If that folder already holds them, keep them.

The pack also puts a newer `nvngx_dlss.dll` (DLSS 310.9.16, from <https://github.com/NVIDIA/DLSS>) beside `larp.exe`. larp's own DLSS model is the one in `bin\dlss\`; whether OptiScaler needs a copy beside it has not been tested here, so copy it too if DLSS does not come up.

### `OptiScaler.ini`

Change these lines and leave the rest at `auto`:

```ini
[Upscalers]
Dx12Upscaler = dlss

[FrameGen]
Enabled = true
FGInput = dlssg
FGOutput = xefg

[XeFG]
; generated frames to each: 1 = 2x, 2 = 3x, 3 = 4x, 4 = 5x
InterpolationCount = 1
```

Start at 2x. Leave `[DLSS] RenderPresetOverride` at `auto` (see *Known issues*).

### In the game

1. F10: **Upscaler** DLSS, **Frame generator** DLSS, **Frame generation** 2x, Reflex on.
2. Load a save. On the main menu and loading screens no frames are generated.
3. Insert opens OptiScaler's menu (the unlocker's panel is in it). The multiplier is OptiScaler's and the unlocker's to set: `InterpolationCount`, their menu, or with the unlocker's "follow" mode larp's F10 multiplier.

From this build on, larp finds the two tools by their version resource at start and does the rest itself:

- MFG Unlocker in `bin\` (as `winmm.dll`), `bin\mfg\` or `Larp\mfg\` is used without turning on **MFG Unlocker** in F10, and F10 then offers up to 6x.
- With OptiScaler answering for DLSS-G (`FGInput=dlssg` or `nukems`, `Enabled=true`), the Streamline backend is picked. `play.log` says `frame generation: Streamline backend picked for OptiScaler`, and names any Streamline file that is missing.
- The F10 frame generation status says whose frames they are.

On v1.3.0 and older, also turn on F10 → Frames → **MFG Unlocker** (under *Compatibility mods*) and set **Frame generation pacing** to Streamline.

To keep larp from doing this, put one of these in `Larp\user.ps1` where your build has that file (updates keep it), else in `Larp\bin\launch.ps1`:

```powershell
$env:LARP_MFG_UNLOCKER = '0'    # do not use an unlocker found in larp's folder
$env:LARP_FG_BACKEND   = 'ngx'  # keep larp's own frame generation path
```

### Removing it

Delete from `Larp\bin\`: `dxgi.dll`, `winmm.dll`, `OptiScaler.ini`, `libxess_fg.dll`, `libxell.dll`, `libxess.dll`, `RTXMFG-*`, `RTX40MFG-*`, and `D3D12_Optiscaler\` if you added it. The game then runs as before.

## 4. Known issues

- **`OS hardware scheduling disabled`, or DLSS falls back to FSR.** Enable HAGS in Windows and reboot before retrying. If it still fails, check that Streamline initialized its device and swap chain, and inspect the unlocker's status. Failure 120 with `no active wrapper call` can indicate incomplete startup; it is not proof that the DLL is missing or that OptiScaler is required.
- **Flicker of things that stand still on screen while the camera moves (a driven car's bumper and wheels), v1.2.5–v1.2.6.** The Streamline backend gave the generator no camera in those versions (#3838). Fixed in v1.3.0: update.
- **Surfaces shimmer or flicker after installing a pack.** Some packs' `OptiScaler.ini` force a DLSS preset (`[DLSS] RenderPresetOverride = true`, `RenderPresetForAll = 1`). Set `RenderPresetOverride = auto`. larp warns about this line in `play.log`.
- **Black, wrong or late textures, stutter.** XeFG, OptiScaler and DLSS all take video memory that larp's streaming budget does not know about. On an 8 GB card lower the stream budget by about 1 GB, use 2x or 3x, and DLSS Balanced or Performance. 16 GB of system memory is tight as well.
- **"DLSS frame generation could not start on this GPU" (#4478).** That is MFG Unlocker's own message: its DLSS-G start failed on an RTX 20/30 card and it holds frame generation off. Check HAGS and the Streamline startup described above first. If that route remains incompatible, OptiScaler with XeFG is an alternative, or select FSR. The OptiScaler configuration above uses Intel's XeSS frame generator even though the input and F10 option say DLSS.
- **Nothing above 2x in F10.** On v1.3.0 and older this is **MFG Unlocker** (F10 → Frames) being off (importing a settings file without it, or resetting the menu): the unlocker's `winmm.dll` is loaded all the same, but larp holds DLSS at what the card gives. From this build on the unlocker is known by its file. If one of the tools' own files was edited, put the original back.
- **An FPS counter disappears when it is moved out of the top left corner.** Reported once and not traced yet (it is not established whether it was OptiScaler's counter, the unlocker's or larp's F9 panel). Leave the position at its default.
- **`nv-profile --mb`** sets the NVIDIA driver's shader heap for larp. It has nothing to do with frame generation and is not needed for this.
- **Generated frames are not free.** They do not lower input delay; 5x on a card that renders 20 frames a second still answers like 20.

## 5. AMD and Intel

FSR frame generation (2x) and MVFG (up to 6x) are built in and need nothing added. FSR's multi-frame mode is not in the FidelityFX runtime larp loads. The OptiScaler route above starts from DLSS frame generation's inputs, which larp offers on NVIDIA cards only; it is untested on AMD and Intel.
