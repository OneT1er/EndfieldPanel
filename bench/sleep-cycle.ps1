param([switch]$compact,[ValidateRange(1,30)][int]$rounds=3,[ValidateRange(1,600)][int]$seconds=8,[switch]$CheckCpuSensors)
$ErrorActionPreference='Stop'
$exe=(Resolve-Path (Join-Path $PSScriptRoot '../dist/EndfieldPanel/EndfieldPanel.exe')).Path
$base='http://127.0.0.1:18992/'
if(Get-Process -Name EndfieldPanel -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }){throw 'This executable is in use. Stop this copy of the panel before benchmarking.'}
$launchArgs=@('--trial')
if($compact){$launchArgs+='--compact'}
if(!('StreamClock' -as [type])){Add-Type -TypeDefinition 'using System;using System.Runtime.InteropServices;public static class StreamClock{[DllImport("kernel32.dll")]public static extern bool QueryProcessCycleTime(IntPtr h,out ulong ticks);}'}
$rows=[Collections.Generic.List[object]]::new()
$watch=[Diagnostics.Stopwatch]::StartNew()
function Get-TrialProcesses {
 @(Get-Process -Name EndfieldPanel -ErrorAction SilentlyContinue |Where-Object {$_.Path -eq $exe})
}
function Measure-Stage([string]$phase) {
 $psList=@(Get-TrialProcesses)
 if(!$psList.Count -or $p.HasExited){throw "Server lost at $phase"}
 $lib=0;$parentlib=0;$cycles=[UInt64]0;$bytes=[int64]0;$threads=0;$ms=0.0
 foreach($pr in $psList){
  $ticks=[UInt64]0
  if(![StreamClock]::QueryProcessCycleTime($pr.Handle,[ref]$ticks)){throw "clock"}
  $cycles+=$ticks;$bytes+=$pr.PrivateMemorySize64;$ms+=$pr.TotalProcessorTime.TotalMilliseconds;$threads+=$pr.Threads.Count
  $cnt=@($pr.Modules|Where-Object {$_.ModuleName -match '^nv(ml|api64.*)\.dll$'}).Count
  $lib+=$cnt;if($pr.Id -eq $p.Id){$parentlib=$cnt}
 }
 $r=[pscustomobject]@{Phase=$phase;Time=[math]::Round($watch.Elapsed.TotalSeconds,3);Processes=$psList.Count;PrivateMiB=[math]::Round($bytes/1MB,3);GpuDLLs=$lib;HostDlls=$parentlib;Threads=$threads;CPUms=[math]::Round($ms,3);Cycles=$cycles}
 $rows.Add($r)
 if(($parentlib -gt 0 -or $psList.Count -gt 2)){throw 'Host should be free of GPU libraries and share one sampler'}
 if($phase -match '^active|^shared|^single' -and (!$lib -or ($psList.Count -ne 2))){throw 'No GPU worker'}
 if($phase -match '^idle' -and ($lib -gt 0 -or $psList.Count -ne 1)){throw 'GPU not unloaded'}
}
function Open-Screen {
 $obj=[Net.Sockets.TcpClient]::new()
 $obj.ReceiveTimeout=6500
 $obj.Connect('127.0.0.1',18992)
 $stream=$obj.GetStream()
 $data=[Text.Encoding]::ASCII.GetBytes("GET /events HTTP/1.1"+[char]13+[char]10+"Host: 127.0.0.1:18992"+[char]13+[char]10+[char]13+[char]10)
 $stream.Write($data,0,$data.Length)
 $reader=[IO.StreamReader]::new($stream)
 if($reader.ReadLine() -ne 'HTTP/1.1 200 OK'){throw 'SSE failed'}
 [pscustomobject]@{Reader=$reader;Client=$obj}
}
function Read-Frame($s) {
 for($i=0;$i -lt 20;$i++){
  $line=$s.Reader.ReadLine()
  if($null -eq $line){throw 'stream closed early'}
  if($line.StartsWith('data: ')){return ($line.Substring(6)|ConvertFrom-Json)}
 }
 throw 'No data'
}
function Test-Frame($x) {
 foreach($k in @('cpu','gpu','vram','videoTotal','ram','rx','tx')){
  if($null -eq $x.$k){throw "No sensor $k"}
 }
 if($CheckCpuSensors){
  if($null -eq $x.cpuW -or $x.cpuW -le 0 -or $x.cpuW -ge 2000){throw 'No valid CPU package power after warm-up'}
  if($null -eq $x.coreMax -or $x.coreMax -lt 0 -or $x.coreMax -gt 100){throw 'No valid peak logical CPU load after warm-up'}
 }
}
function Close-Screen($s){if($s){$s.Reader.Dispose();$s.Client.Dispose()}}
$a=$null
$b=$null
$p=Start-Process -FilePath $exe -ArgumentList $launchArgs -WindowStyle Hidden -PassThru
try{
 Start-Sleep -Milliseconds 440
 if($p.HasExited){throw 'Startup failed'}
 Measure-Stage 'initial'
 $pageResult=Invoke-WebRequest -Uri $base -UseBasicParsing -TimeoutSec 4
 if($pageResult.StatusCode -ne 200){throw 'html'}
 Measure-Stage 'home'
 for($round=1;$round -le $rounds;$round++){
  $connect=[Diagnostics.Stopwatch]::StartNew()
  $a=Open-Screen
  $first=Read-Frame $a
  $firstMs=$connect.ElapsedMilliseconds
  if($null -eq $first.gpu){throw 'No GPU on wake'}
  $full=Read-Frame $a
  $secondMs=$connect.ElapsedMilliseconds
  for($n=0;$n -lt 2;$n++){$full=Read-Frame $a}
  Test-Frame $full
  Measure-Stage "active$round"
  for($n=0;$n -lt $seconds;$n++){$x=Read-Frame $a;Test-Frame $x}
  Measure-Stage "activeEnd$round"
  $b=Open-Screen
  $copy=Read-Frame $b
  Test-Frame $copy
  Measure-Stage "shared$round"
  Close-Screen $a;$a=$null
  for($n=0;$n -lt 2;$n++){$x=Read-Frame $b;Test-Frame $x}
  Measure-Stage "single$round"
  $timer=[Diagnostics.Stopwatch]::StartNew()
  Close-Screen $b;$b=$null
  do{Start-Sleep -Milliseconds 45}while(@(Get-TrialProcesses).Count -gt 1 -and $timer.ElapsedMilliseconds -lt 4000)
  $elapsed=$timer.ElapsedMilliseconds
  Measure-Stage "idle$round"
  Start-Sleep -Milliseconds 2200
  Measure-Stage "idleEnd$round"
  Write-Output "Round $round, first GPU $firstMs ms, second frame $secondMs ms, post-close check $elapsed ms, idle cycles delta $($rows[-1].Cycles-$rows[-2].Cycles)"
 }
}finally{
 Close-Screen $a;Close-Screen $b
 if(!$p.HasExited){Start-Process -FilePath $exe -ArgumentList '--trial','--stop' -WindowStyle Hidden -Wait;[void]$p.WaitForExit(5000)}
 $csvOptions=@{}
 if($PSVersionTable.PSVersion.Major -lt 6){$csvOptions.NoTypeInformation=$true}
 $rows|Export-Csv -LiteralPath (Join-Path $PSScriptRoot 'last-run.csv') -Encoding UTF8 @csvOptions
 $rows|Format-Table -AutoSize
 if(@(Get-TrialProcesses).Count){throw 'Test process remained'}
}
