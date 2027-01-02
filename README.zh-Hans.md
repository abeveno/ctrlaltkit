<p align="center"><img src="assets/logo.png" width="420" alt="Ctrl-Alt-Kit"></p>

# Ctrl-Alt-Kit

[English](README.md) · [Tiếng Việt](README.vi.md) · [Bahasa Indonesia](README.id.md) · [Português](README.pt-BR.md) · [日本語](README.ja.md) · [한국어](README.ko.md) · **简体中文** · [繁體中文](README.zh-Hant.md)

在 Windows 资源管理器的右键菜单中转换文件、截图和录屏。免费、开源，用 Rust 编写。

所有处理都在您的电脑上完成。除“Google Drive”工具外，不会把文件发送到任何地方。应用每天最多向 github.com 询问一次是否有新版本（[隐私说明](PRIVACY.md)，英文）。

自 0.21 起还提供文本和代码编辑器、应用卸载工具，以及支持 OpenVPN、WireGuard 和 Surfshark 的 VPN。

![Ctrl-Alt-Kit](docs/images/command.gif)

| | |
|---|---|
| ![查看几乎所有文件](docs/images/viewer.png) | ![双窗格管理文件](docs/images/files.png) |
| 查看几乎所有文件 | 双窗格管理文件 |
| ![所有工具都在一个窗口](docs/images/home.zh-Hans.png) | ![自动处理的文件夹](docs/images/watch.png) |
| 所有工具都在一个窗口 | 自动处理的文件夹 |

## 安装

| 文件 | 说明 |
|---|---|
| `CtrlAltKit-<版本>-setup.exe` | 为当前用户安装，无需管理员权限，并启用右键菜单 |
| `CtrlAltKit-<版本>-portable.zip` | 解压即可运行，设置保存在同一文件夹 |

请在[发布页面](https://github.com/abeveno/ctrlaltkit/releases)下载。需要 64 位 Windows 10 或 11。文件尚未进行代码签名，SmartScreen 可能会提示警告。
界面语言跟随 Windows，可在“设置 > 应用程序 > 语言”中更改。

## 为中文用户准备

- **中文 AI 语音**（[Kokoro-82M](https://huggingface.co/hexgrad/Kokoro-82M)，8 种声音），用于制作有声书和配音。
- **中文语音转文字和字幕**（[tinyasr](https://github.com/dkaraush/tinyasr)，约 48 MB）。
- **简体中文文字识别 (OCR)**，也可以使用 Windows 自带的识别。汉字之间不会再出现多余的空格。
- **用微信发送**：文件会先复制好并打开微信，选择联系人后按 Ctrl+V。
- **命令框听得懂中文**：输入“抠图”“压缩图片200kb”“翻译成英文”即可。
- 正确读取旧的 GBK 文本和 ZIP 文件名。
- 只显示适合您语言的 AI 模型。

## 可以做什么

| 右键单击 | 工具 |
|---|---|
| 图片 | 转换格式、去除背景\*、放大变清晰\*、消除物体\*、裁剪为 1:1、4:5、9:16、16:9、添加标志、压缩到指定大小、提取文字 (OCR)、删除 EXIF 和 GPS |
| 视频 | 转换格式、提取声音为 MP3、字幕\*、翻译字幕\*、配音\*、分离人声\*、剪掉静音、横屏转竖屏、压缩到指定大小 |
| 音频 | 转换格式、语音转文字\*、降噪、统一音量 |
| PDF、Word | 合并、拆分、压缩、OCR、朗读、有声书\* |
| Excel、CSV | 查看和编辑 CSV、合并、删除重复行、按列拆分、快速图表 |
| 服务器 | 文件管理器支持 FTP 和 SFTP，类似 PuTTY 的 SSH 终端；账户加密保存 |
| 已删除的文件 | 从 NTFS、FAT、exFAT 驱动器和存储卡恢复（Windows） |
| 压缩包 | 解压 ZIP、RAR、7Z、TAR、ISO 等，支持密码 |
| 文件夹 | 查找重复文件、查看空间占用、整理文件 |

还有可打开约 340 种文件的查看器、双窗格文件管理器、不重新编码的视频剪切、流程（依次运行多个工具）以及文件夹监视。

## AI 模型

带 \* 的工具使用在您电脑上运行的 AI 模型。安装包不含这些模型，请在“设置 > 组件”中下载和删除。
翻译使用 [Hy-MT3](https://huggingface.co/tencent/Hy-MT3-1.8B-GGUF)。未经本人同意，请勿用 AI 语音模仿他人。

## 命令框

在资源管理器中选中文件，按 `Ctrl + Alt + K`，然后输入您想做的事。隐藏工具栏开启时可以使用此快捷键。

## 键盘、保持唤醒和批量重命名

- **输入法**（“设置 > 输入法”）：在所有程序中用拼音输入简体中文，支持整句和首字母缩写，按 Shift 开关。首次使用需下载词库（16 MB）。也支持注音、日语、韩语、越南语和葡萄牙语重音符号。
- **键盘**（“设置 > 键盘”）：更改按键的作用，或给快捷键指派任务：输入一段文字、打开程序或网页、运行 Ctrl-Alt-Kit 的功能。PowerToys 中的设置可以导入。
- **保持唤醒**（“设置 > 保持唤醒”）：在您选择的时间内电脑不会睡眠。
- **批量重命名文件**：右键单击文件即可打开，更改前可以看到所有新名称，也可以撤销。

## 截图和录屏

指针碰到屏幕上边缘时会滑出隐藏工具栏。`PrtSc` 截取全屏，`Ctrl + PrtSc` 截取区域，`Ctrl + Alt + PrtSc` 截取滚动窗口，`Ctrl + Shift + PrtSc` 录制屏幕。

## 更多

完整说明、命令行和构建方法见[英文 README](README.md)，各版本的变化见[更新日志](CHANGELOG.md)。翻译文件是 `crates/fc-model/lang/zh-Hans.po`，欢迎指正。许可证：GPL v3。
