@echo off
setlocal
if exist "%~dp0access.txt" goto launch
chcp 65001 >nul
set "PANEL_DIR=%~dp0"
echo Endfield Panel  /  首次启动
echo 请选择与 iPad 在同一可信局域网的地址。此网络中的其他设备也能查看监控数据。
powershell.exe -NoLogo -NoProfile -Command ^
  "$ErrorActionPreference='Stop'; $addresses=@(" ^
  "foreach($nic in [Net.NetworkInformation.NetworkInterface]::GetAllNetworkInterfaces()){" ^
  "  if($nic.OperationalStatus -ne 'Up' -or [int]$nic.NetworkInterfaceType -notin 6,71){continue};" ^
  "  foreach($entry in $nic.GetIPProperties().UnicastAddresses){" ^
  "    $ip=$entry.Address.IPAddressToString;" ^
  "    if($ip -match '^(10\.|172\.(1[6-9]|2[0-9]|3[01])\.|192\.168\.)'){" ^
  "      [pscustomobject]@{Name=$nic.Name;IP=$ip}" ^
  "    }" ^
  "  }" ^
  "});" ^
  "if(!$addresses.Count){Write-Host '未找到可用的局域网地址，请先连接 Wi-Fi 或网线。';exit 1};" ^
  "for($i=0;$i -lt $addresses.Count;$i++){Write-Host ($i+1) $addresses[$i].Name $addresses[$i].IP};" ^
  "Write-Host '输入编号并回车，直接回车选第 1 项，输入 0 取消';" ^
  "$choice=[Console]::ReadLine(); if($null -eq $choice){exit 1};" ^
  "if($choice -eq ''){$choice='1'};" ^
  "if($choice -notmatch '^[1-9][0-9]{0,3}$' -or [int]$choice -gt $addresses.Count){exit 1};" ^
  "$url='http://'+$addresses[[int]$choice-1].IP+':8899/';" ^
  "$file=Join-Path $env:PANEL_DIR 'access.txt';" ^
  "Out-File -LiteralPath $file -InputObject $url -Encoding Ascii -NoClobber;" ^
  "Write-Host '请在 iPad 的 Safari 中打开' $url"
if errorlevel 1 (
  echo 未完成配置。可重新启动，或按照使用说明手动配置。
  pause
  exit /b 1
)
start "" "%~dp0EndfieldPanel.exe"
echo 地址已保存到 access.txt。关闭此窗口后监控仍会在后台运行。
pause
exit /b 0

:launch
start "" "%~dp0EndfieldPanel.exe"
