$ErrorActionPreference='Stop'
Set-Location $PSScriptRoot
$running=@(Get-Process larp,larp_game -ErrorAction SilentlyContinue)
if($running.Count -ne 0){throw 'Please fully close larp before running CPU benchmarks.'}
$stamp=Get-Date -Format 'yyyyMMdd-HHmmss'
$out=Join-Path $PSScriptRoot ('results-'+$stamp)
New-Item -ItemType Directory -Force -Path $out|Out-Null
[pscustomobject]@{Date=[DateTime]::UtcNow.ToString('o');CPU=(Get-CimInstance Win32_Processor|Select-Object Name,NumberOfCores,NumberOfLogicalProcessors);OS=(Get-CimInstance Win32_OperatingSystem|Select-Object Caption,Version,BuildNumber);PowerPlan=(& powercfg /getactivescheme|Out-String).Trim();Affinity='logical CPU 2 (mask 4), benchmark process only';Priority='Normal';GameRunning=$false;Binaries=@(Get-FileHash *.exe -Algorithm SHA256|Select-Object Path,Hash)}|ConvertTo-Json -Depth 5|Set-Content (Join-Path $out 'metadata.json')
function Run-Checked($file,$arguments,$name){
 $p=Start-Process -FilePath (Join-Path $PSScriptRoot $file) -ArgumentList $arguments -PassThru -NoNewWindow -RedirectStandardOutput (Join-Path $out ($name+'.csv')) -RedirectStandardError (Join-Path $out ($name+'.log'))
 $null=$p.Handle
 $p.ProcessorAffinity=[IntPtr]4
 $p.WaitForExit();$p.Refresh()
 if($p.ExitCode -ne 0){throw "$name failed: $($p.ExitCode)"}
 $rows=@(Import-Csv (Join-Path $out ($name+'.csv')))
 $expected=60*[int]$arguments[0]
 if($rows.Count -ne $expected){throw "$name incomplete: $($rows.Count) rows, expected $expected"}
}
& .\draw-table-tests.exe --test-threads=1 --nocapture *> (Join-Path $out 'regression-tests.log')
if($LASTEXITCODE -ne 0 -or [IO.File]::ReadAllText((Join-Path $out 'regression-tests.log')) -notmatch 'test result: ok\.') {throw 'Regression tests failed or did not finish'}
if(Test-Path '.\larp-gpu-tests.exe'){
 foreach($filter in @('draw::','descriptor::','tablefill::','pipeline::blobs::')){
  $name=$filter.Replace('::','-').TrimEnd('-')
  & .\larp-gpu-tests.exe $filter --test-threads=1 --nocapture *> (Join-Path $out ($name+'-tests.log'))
  if($LASTEXITCODE -ne 0 -or [IO.File]::ReadAllText((Join-Path $out ($name+'-tests.log'))) -notmatch 'test result: ok\.') {throw "$filter GPU regression tests failed or did not finish"}
 }
}
Run-Checked 'draw-table-bench.exe' @('15') 'timing-a'
Run-Checked 'draw-table-allocations.exe' @('3') 'allocations'
Run-Checked 'draw-table-bench.exe' @('15') 'timing-b'
Write-Output $out
