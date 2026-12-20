# MiControl (Rust)

MiControl 的 Rust 重写版：**单个进程**（托盘 + 控制逻辑 + 设置窗口），不再有 .NET 服务和托盘两个进程。

## 构建

需要 Rust（GNU 工具链 + WinLibs MinGW 的 dlltool）：
```
cargo build --release
```
产物：`target\release\micontrol.exe`，旁边需要 `app.ico`。

## 功能

- MIFS ACPI-WMI：读取/写入运行模式、充电上限、电池健康、适配器功率
- 运行模式：ECO / 静音 / 智能 / 性能 / 全速；插电/拔电自动切换
- 充电上限 40–100%
- 启动、插电/拔电、唤醒：应用并读回校验；定时校验（电量刷新间隔 `RefreshMinutes`，默认 5 分钟）
- 异常写 `C:\ProgramData\MiControl\mi.log`（最多 100 条）
- 设置窗口：状态、两个电源模式下拉、刷新间隔、5 个快捷键（Fn+F4/F7/F8/F9/自定义键）
- 快捷键动作：麦克风静音（CoreAudio）、投影 Win+P、Windows 设置、启动程序、模拟按键、切换分辨率（带 OSD）
- 托盘菜单：运行模式 / 充电上限 / 亮屏时间 / 睡眠时间 / 休眠时间 / 设置 / 退出
- 亮屏/睡眠/休眠超时（0/5/10/15/30/60 分钟）：只写当前电源状态（AC/DC），并自动保持 亮屏<=睡眠<=休眠
- 运行模式 → Windows 电源模式（仅当模式改变时）：
  - ECO → 节能模式（`SUB_ENERGYSAVER` 电池阈值 100 = “使用电池”）
  - 静音 → 最佳能效；智能 → 平衡；性能/全速 → 最佳性能（`PowerSetActiveOverlayScheme`）
- 单实例；`state.json` 与 1.2.x 兼容（含 `OnAcMode` / `OnBatteryMode` / `Hotkeys`）

## 开机自启

需要管理员权限（MIFS），因此用**任务计划程序**（登录时触发，最高权限）而不是 HKCU Run：

```powershell
$a = New-ScheduledTaskAction -Execute "C:\Program Files\MiControl\micontrol.exe" -WorkingDirectory "C:\Program Files\MiControl"
$t = New-ScheduledTaskTrigger -AtLogOn -User "$env:USERDOMAIN\$env:USERNAME"
$t.Delay = 'PT5S'
$pr = New-ScheduledTaskPrincipal -UserId "$env:USERDOMAIN\$env:USERNAME" -LogonType Interactive -RunLevel Highest
Register-ScheduledTask -TaskName MiControl -Action $a -Trigger $t -Principal $pr -Force
```

**注意**：exe 不能放在带 Low Integrity 标签的目录（例如某些沙箱工作区），否则进程以低完整性运行，
`Shell_NotifyIcon` 会被 UIPI 拦住导致托盘图标不显示。请放在 `C:\Program Files\MiControl\`。
