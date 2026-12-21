# Endfield Panel

把横放的 iPad 变成 Windows 电脑的硬件监控副屏。电脑每秒推送一次读数，iPad 用 Safari 打开局域网地址即可。最后一个页面断开后，采集进程退出，显卡监控库随之释放。

**Windows x64 · Rust 服务 v1.1.2 · iPad Pro 11 英寸横屏**

**[下载 Windows x64 免安装包](https://github.com/OneT1er/EndfieldPanel/releases/latest/download/EndfieldPanel-win-x64.zip)**　·　[版本说明与校验值](https://github.com/OneT1er/EndfieldPanel/releases/latest)

![v1.1.2 监控首页，包含 CPU、GPU、内存、磁盘、网络、外设电量、散热和功耗读数](docs/images/dashboard.jpg)

两张截图均取自 v1.1.2 的离线演示模式，使用模拟读数。浏览器视口为 1194 × 834，对应 2021 款 11 英寸 iPad Pro 横屏的 2388 × 1668 像素屏幕。

## 快速开始

1. 在 Windows 电脑上将 [免安装包](https://github.com/OneT1er/EndfieldPanel/releases/latest/download/EndfieldPanel-win-x64.zip) 完整解压到一个新文件夹。`EndfieldPanel.exe`、启动脚本和 `ui` 在同一层，无需安装 Rust。
2. 双击 `启动监控.cmd`。首次启动时，选择与 iPad 同一局域网的网卡地址。只有一个地址时直接按回车即可。后续启动会沿用保存在 `access.txt` 中的地址。
3. 在 iPad 的 Safari 中输入窗口里显示的完整地址。右上角显示「实时监控」就已连上。电脑上也可以打开 [本机预览](http://127.0.0.1:8899/)。

**从 v1.1.0 或 v1.1.1 升级**　先在原目录运行 `停止监控.cmd`，备份自己改过的网页或壁纸。将新包完整解压到原目录并覆盖同名文件，包括 `EndfieldPanel.exe`、`ui` 和字体协议。保留原来的 `access.txt` 和登录快捷方式。双击 `启动监控.cmd`，在 iPad 上刷新一次页面即可加载新版界面。

**换了网络？** 先双击 `停止监控.cmd`。将 `access.txt` 改名备份，再运行启动脚本重新选择。也可以将 [access.example.txt](packaging/windows/access.example.txt) 复制为 `access.txt`，用 `ipconfig` 查到的电脑局域网 IPv4 地址替换示例 IP，保留端口和末尾的斜杠。

```text
http://192.168.1.100:8899/
```

**只想预览界面？** 直接在电脑浏览器打开 `ui/index.html`，可切换日常、游戏和待机三种模拟负载。实时读数需要通过 HTTP 访问。

> 仅在可信局域网使用。服务使用 HTTP，无登录验证。它监听本机回环地址和指定的私有 IPv4 地址，允许同子网内最多一个 `/24` 范围的设备查看硬件、磁盘容量及外设信息。请勿把 8899 端口映射到公网。

## 看数据与换壁纸

- **性能**　CPU、GPU 卡片显示 60 秒曲线、温度、频率、功耗及本次连接以来的峰值，温度或占用过高时卡片转为橙色。点 CPU、GPU 或内存卡片查看详情。网络曲线可切换最近 30、60、120 秒，黄色表示下载，蓝色表示上传。
- **功耗**　「整机功耗」只合计 CPU 与 GPU 的功耗，不含主板、内存等其他用电。任一读数缺失时，合计显示横线，这一帧也不参与峰值和最近 60 秒均值的计算。
- **散热与磁盘**　各盘占用显示在「内存 · 存储」卡片中，超过 80% 标为橙色。点散热卡片查看 CPU 风扇、机箱风扇、水泵和三路显卡风扇，以及各盘可用容量。首页取三路显卡风扇中的最高转速，0 RPM 时图标停转。服务只读转速，不控制风扇。
- **壁纸与桌宠**　右上角可切换庄方宜、诀、双人、Q 版和动态背景。两位桌宠可以拖动，平时轻点庄方宜查看 CPU，轻点诀查看 GPU。高负载或低电量会触发不同的提醒。
- **字体**　界面使用 HarmonyOS Sans SC 的 Medium 与 Bold 两个字重（`ui/` 下的原版 TTF，合计约 16 MB）。iPad 首次打开时下载一次，之后缓存 7 天；字体文件缺失时自动回退到系统字体。

![散热与磁盘详情，显示六路转速、两个盘符和系统运行时间](docs/images/cooling.jpg)

## 采集来源

| 项目 | 来源 | 更新间隔 |
| --- | --- | --- |
| CPU 使用率与频率、内存、网络 | Windows 系统计数器和网卡统计 | 1 秒 |
| 显卡负载、频率、显存与功耗 | 默认使用 NVIDIA 驱动附带的 NVML | 1 秒 |
| CPU 封装功耗、单线程峰值 | Windows 的 RAPL 封装计数器和各逻辑处理器使用率，缺项时分别尝试 FanControl | Windows 1 秒，FanControl 约 4 秒 |
| CPU 温度、风扇和水泵 | [FanControl](https://github.com/Rem0o/FanControl.Releases) 本机命名管道 | 约 4 秒 |
| 外设电量与充电状态 | 本机 EasyBluetooth 的 `127.0.0.1:18080/api/v1/status` | 10 秒 |
| 磁盘容量 | Windows 文件系统 | 60 秒 |

FanControl 和 EasyBluetooth 需要另行运行。未接入时对应读数可能为空。当前 [传感器编号](src/devices.rs) 按 AMD CPU、NCT6701D 及 RTX 5070 Ti 的测试机配置，换主板或显卡后需核对编号和风扇对应关系。显卡温度优先读取 FanControl，默认模式可从 NVML 补读。

## 启动、休眠与唤醒

直接启动 EXE 或运行 `启动监控.cmd` 使用低 CPU 模式。用 `停止监控.cmd` 退出服务。需要登录后自动启动时，按 `Win + R` 输入 `shell:startup`，把 `EndfieldPanel.exe` 的快捷方式放进去，保留原目录中的 EXE、网页和配置。

| 运行方式 | 打开页面时的私有内存 | 全部断开后 | 适用场景 |
| --- | ---: | ---: | --- |
| 默认低 CPU | 28.34–29.42 MiB | 1.21–1.24 MiB | 长时间亮屏，显卡功耗与频率每秒刷新 |
| `--compact` 省内存 | 10.15–10.31 MiB | 1.23 MiB | 更低内存占用，CPU 开销较高，显卡功耗与频率每 4 秒刷新 |

用 `切换至低CPU模式.cmd` 或 `切换至省内存模式.cmd` 重启切换。下次正常启动回到默认模式。省内存模式使用 NVAPI，功耗按测试卡出厂基准 300 W 换算，其他显卡可能不准。接口不支持时回退到 NVML。

打开网页或壁纸只需一个常驻进程。第一块屏订阅 `/events` 后，服务用同一个 EXE 启动临时采集进程。多个页面共享一份采样。iPad 锁屏或切到后台时网页关闭订阅，最后一条连接断开后，采集进程退出，常驻进程等待下一次连接。还有其他页面开着，或 Wi-Fi 突然断开尚未超时，都会推迟释放。

表中列出 v1.1.1 在 Windows 本机回环测试中所有面板进程的合计私有内存。省内存模式测了一轮，低 CPU 模式测了三轮，每轮先后接入两个页面，再依次断开。在低 CPU 模式下，最后一条连接关闭后约 **1.02–1.78 秒** 确认采集进程退出，剩余进程未加载显卡库。从订阅到首帧 GPU 数据耗时 **192–218 毫秒**。这些时间不含 iPad 恢复网络或 Safari 调度时间。CPU 占用率和网速需要两次采样，通常从第二帧开始显示。

[低 CPU 记录](bench/sleep-lowcpu.csv) · [省内存记录](bench/sleep-compact.csv) · [断开与恢复耗时](bench/sleep-timing.csv)

## 排查连接问题

- **电脑也打不开**　检查 `startup-error.txt`、`access.txt` 中的 IP 和端口，以及 `ui` 是否完整。电脑 IP 变更后应更新配置并重启服务。
- **电脑能开，iPad 打不开**　确认 iPad 使用电脑的局域网地址，双方在同一网段，路由器未开启客户端隔离。检查 Windows 防火墙是否允许此程序在专用网络接入。
- **开机后有温度，CPU 功耗却为空**　FanControl 后台服务可能只提供温度与风扇数据。v1.1.2 优先读取 Windows 的 `RAPL_Package0_PKG`，只显示第一个 CPU 封装的功率。两种来源均不可用时显示横线。可在 PowerShell 中运行 `Get-Counter '\Energy Meter(RAPL_Package0_PKG)\Power' -MaxSamples 3` 核对毫瓦读数。
- **升级 FanControl 后转速和温度全部变成 0**　从 v1.1.1 起兼容 FanControl V284 和 V289 的两种读数格式。旧版用户可按上面的升级步骤更新程序和网页。若只有显卡风扇为 0 RPM，请与 FanControl 中的实际转速对照。
- **电量或转速缺失**　先确认 EasyBluetooth 或 FanControl 能读到对应设备，再核对接口及传感器编号。

## 从源码构建

仓库提供 Rust 源码、[网页资源](ui/) 和 [Windows 启动脚本](packaging/windows/)。预编译的 EXE 随 [Release](https://github.com/OneT1er/EndfieldPanel/releases/latest) 分发。使用 Windows x64 和 Rust 1.100.1 验证过的构建步骤如下，在仓库根目录用 PowerShell 执行。

```powershell
cargo test --release --locked
cargo build --release --locked
.\packaging\package.ps1
```

打包脚本生成 `dist/EndfieldPanel-win-x64.zip`。将它解压到 `dist/EndfieldPanel`，完成首次启动配置，再停止该实例，即可在带 NVIDIA 驱动的测试机上运行 [休眠复测脚本](bench/sleep-cycle.ps1)。脚本通过回环端口 18992 模拟两块屏幕，结束后关闭测试实例并生成 `bench/last-run.csv`。

```powershell
.\bench\sleep-cycle.ps1 -rounds 3
.\bench\sleep-cycle.ps1 -compact -rounds 1
```

在有 CPU 封装功率计数器的电脑上，可以加上 `-CheckCpuSensors`。脚本会在每次唤醒预热后检查功耗和单线程峰值，发现缺失或越界会停止并报错。

[HTTP 入口](src/main.rs) · [订阅管理](src/stream.rs) · [采集进程](src/collector.rs) · [Windows 计数器](src/system.rs) · [NVML](src/graphics.rs) · [NVAPI](src/compact.rs) · [网页](ui/index.html)

## 致谢与素材说明

感谢鹰角网络（Hypergryph）提供的《明日方舟：终末地》角色美术与宣传素材，让庄方宜和诀能在副屏上陪伴大家。

本项目为非官方个人作品，与鹰角网络无隶属或赞助关系。角色、美术、标识及相关素材的权利归各自权利人所有。仓库未授予第三方素材的再分发许可。

## 字体声明

本软件界面使用 HarmonyOS Sans 字体（© 2021 Huawei Device Co., Ltd.）。`ui/HarmonyOS_Sans_SC_Medium.ttf` 与 `ui/HarmonyOS_Sans_SC_Bold.ttf` 为未经修改的原版文件，取自 [OpenHarmony resources](https://github.com/openharmony/resources)，依《HarmonyOS Sans 字体许可协议》随软件分发，协议全文见 [LICENSE_HarmonyOS_Sans.txt](LICENSE_HarmonyOS_Sans.txt)。字体不单独分发，也不得修改后再分发。
