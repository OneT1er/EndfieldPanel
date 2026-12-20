@echo off
setlocal
set "PANEL_EXE=%~dp0EndfieldPanel.exe"
powershell.exe -NoLogo -NoProfile -NonInteractive -WindowStyle Hidden -Command "$ErrorActionPreference='Stop'; $exe=$env:PANEL_EXE; $p=Get-Process -Name EndfieldPanel -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }; if($p){ Start-Process -FilePath $exe -ArgumentList '--stop' -WindowStyle Hidden -Wait; foreach($instance in @($p)){if(!$instance.WaitForExit(6000)){exit 1}} }; Start-Process -FilePath $exe -ArgumentList '--compact' -WindowStyle Hidden"
if errorlevel 1 (
 echo Unable to change mode. Please check the running panel.
 pause
)
endlocal
