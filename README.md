# 小柴窝窝 ShibaWowo

小柴软件的安装管理器：安装、更新、换版本、卸载。单文件，不用安装，直接运行。

- **小**：Windows 版约 620 KB，已包含 17 个软件的图标。界面用系统自带的绘图和字体，不带浏览器内核。
- **安全**：只从 `github.com/Wonvy` 和 `dl.shibappt.com` 下载，SHA-256 对不上就不安装。
- **多语言**：简体中文、繁體中文、English、日本語、한국어、Español、Français、Deutsch。跟随系统语言，也可以在左下角切换。
- 浅色、深色跟随系统。
- **省心**：下载断了自动续传；要更新的软件还开着，就等它关掉再继续；任务没完成时关窗口会先问一声。
- **自己保持最新**：ShibaWowo 打开时在后台更新自己，不打断使用，下次打开就是新版。列表里的软件不会自动更新，由你决定。

## 使用

点右边的按钮安装、更新或打开；点一行展开，可以换成其他版本或卸载，点版本号看更新内容。下载时点按钮可以取消。

键盘：`Tab` / `↑` `↓` 移动，`Enter` 确认，`Esc` 收起，`F5` 刷新。

命令行：

```
shibawowo list
shibawowo install ShibaFont [版本]
shibawowo uninstall ShibaFont
shibawowo update               # 更新 ShibaWowo 自己
```

更新或卸载前要先关闭那个软件（ShibaPPT 要关 PowerPoint，ShibaCAD 要关 AutoCAD），免得没保存的内容丢失。窗口里会一直等到你关掉它，命令行会直接报错。卸载不删除你的数据。

## 各系统怎么安装

| 系统 | 做法 |
|---|---|
| Windows 10 / 11 | 静默运行各软件自己的安装程序，和手动安装的结果一样；手动装过的也能识别 |
| macOS 11+ | 从 dmg / zip 复制到“应用程序”；换下来的旧版进废纸篓 |
| Linux | AppImage 放在 `~/.local/share/shibawow/apps`，并加到应用菜单；窗口需要 GTK 3。用 deb / rpm 装的识别不到 |

当前系统没有安装包的软件不会显示。每个软件列出最近 20 个发布里能用的版本。
版本清单由 GitHub Actions 大约每半小时汇总一次（`index` 分支的 `index.json`），所以新版本发布后最多晚一会儿才出现。5 分钟内重新打开会直接用上次的结果。清单读不到时改为直接问 GitHub 接口；那里对匿名访问限流，可以设置环境变量 `GITHUB_TOKEN`，它只会发给 GitHub 的接口。

读屏软件：Windows 和 macOS 能读出并操作每个按钮；Linux 上只在用键盘移动时念出当前按钮。

## 开发

```
cargo run                     # 运行
cargo test                    # 测试
sh tools/build.sh             # 最小体积的发布版，先 rustup component add rust-src
```

- **加一个软件**：在 `apps.txt` 加一行，把图标放进 `assets/icons/<名称>.png`（`tools/icons.py` 负责压缩），在每个 `lang/*.txt` 加一行说明。
- **换主程序图标**：Windows 用 `assets/icon.ico`，macOS 用 `assets/icon/<尺寸>.png`。
- **加一种语言**：加 `lang/<代码>.txt`，在 `src/i18n.rs` 的 `LANGS` 里加一行。
- **发布**：改 `Cargo.toml` 的版本号，推送同号的 `v*` 标签，`.github/workflows/build.yml` 会构建四种程序、测试并发布。发布后手动运行 `selfupdate.yml`，确认旧版能更新到新版。
- **版本清单**：`tools/index.py` 和 `.github/workflows/index.yml`。GitHub 会停掉 60 天没有提交的仓库的定时任务，停了就到 Actions 页面重新启用。

`src/ui.rs` 是共用的界面，`src/app.rs` 是共用的流程，`src/win.rs`、`src/mac.rs`、`src/linux.rs` 是各系统的部分，`src/reader.rs` 是 Windows 的读屏支持。
