# ShibaWow

小柴软件的安装管理器：安装、更新、换版本、卸载。单文件，不用安装，直接运行。

- **小**：Windows 版约 350 KB，已包含 18 个软件的图标。界面用系统自带的绘图和字体，不带浏览器内核。
- **安全**：只从 `github.com/Wonvy` 和 `dl.shibappt.com` 下载，SHA-256 对不上就不安装。
- **多语言**：简体中文、繁體中文、English、日本語、한국어、Español、Français、Deutsch。跟随系统语言，也可以在左下角切换。
- 浅色、深色跟随系统。

## 使用

点右边的按钮安装、更新或打开；点一行展开，可以换成其他版本或卸载。下载时点按钮可以取消。

键盘：`Tab` / `↑` `↓` 移动，`Enter` 确认，`Esc` 收起，`F5` 刷新。

命令行：

```
shibawow list
shibawow install ShibaFont [版本]
shibawow uninstall ShibaFont
```

更新或卸载前要先关闭那个软件（ShibaPPT 要关 PowerPoint，ShibaCAD 要关 AutoCAD），免得没保存的内容丢失。卸载不删除你的数据。

## 各系统怎么安装

| 系统 | 做法 |
|---|---|
| Windows 10 / 11 | 静默运行各软件自己的安装程序，和手动安装的结果一样；手动装过的也能识别 |
| macOS 11+ | 从 dmg / zip 复制到“应用程序”；换下来的旧版进废纸篓 |
| Linux | AppImage 放在 `~/.local/share/shibawow/apps`，并加到应用菜单；窗口需要 GTK 3。用 deb / rpm 装的识别不到 |

当前系统没有安装包的软件不会显示。每个软件列出最近 20 个发布里能用的版本。GitHub 对匿名访问每小时限 60 次，每次刷新约用 15 次，所以 10 分钟内重新打开会直接用上次的结果。多人共用一个网络时更容易碰到限制，可以设置环境变量 `GITHUB_TOKEN`，它只会发给 GitHub 的接口。

## 开发

```
cargo run                     # 运行
cargo test                    # 测试
sh tools/build.sh             # 最小体积的发布版，先 rustup component add rust-src
```

- **加一个软件**：在 `apps.txt` 加一行，把图标放进 `assets/icons/<名称>.png`（`tools/icons.py` 负责压缩），在每个 `lang/*.txt` 加一行说明。
- **加一种语言**：加 `lang/<代码>.txt`，在 `src/i18n.rs` 的 `LANGS` 里加一行。
- **发布**：推送 `v*` 标签，`.github/workflows/build.yml` 会构建四种程序、测试并发布。

`src/ui.rs` 是共用的界面，`src/app.rs` 是共用的流程，`src/win.rs`、`src/mac.rs`、`src/linux.rs` 是各系统的部分。
