# ps5-baidupan（baidu-ps5）

在越狱 PS5 上直接运行的百度网盘客户端。把 [BaiduPCS-Rust](https://github.com/komorebiCarry/BaiduPCS-Rust) 编译成 PS5 payload，发到主机上即可运行；在同一局域网的手机或电脑浏览器里打开网页管理，下载的游戏可以直接在主机上解压、安装。

> 当前版本：1.0.4（标签 `ps5-v1.0.4`），在 PS5 13.60 真机上日常使用。
> 非官方项目，与百度、索尼无关；请使用自己的账号，仅供个人使用。

## 功能

**网盘（继承自 BaiduPCS-Rust）**
- 扫码登录、多账号；网盘文件浏览、搜索、复制 / 移动 / 重命名 / 删除
- 多线程下载、断点续传；文件夹下载；上传（含秒传）
- 转存、分享直下、分享管理、分享同步、离线下载、自动备份、客户端加密
- 网页实时进度（WebSocket）

完整的上游功能说明见 [docs/README-upstream.md](docs/README-upstream.md)。

**PS5 上新增的**
- **一个文件就能运行**：网页打包在 payload 里，发给 ELF 加载器即可，主机通知里会显示网页地址
- **本地文件管理**：浏览内置存储、M.2 扩展存储和 USB；上传、下载到浏览器、预览图片和文本、复制 / 移动 / 压缩 / 校验、改权限、删除
- **一键解压**：zip / 7z / rar，支持密码和分卷（`.7z.001`、`.partN.rar`）；同一个压缩包不会重复解压
- **一键安装 pkg**：交给主机的安装服务在后台安装，可以自定义安装通知里显示的名称
- **待机继续工作**：按电源键待机后，内置存储和 M.2 扩展存储上的下载、上传、解压、文件操作会继续进行，做完主机再睡（见下文）
- **重新下载**：已完成的文件（例如损坏的某个分卷）可以一键重新下载
- **下载提速**：每个下载线程一条独立连接，加大 socket 接收缓冲；内置存储上预分配文件空间

## 运行环境

- 已越狱、运行着 ELF 加载器（监听 9021 端口）的 PS5，例如 elfldr；Payload 管理器（pldmgr）也可以
- 已测试固件：13.60
- PS5 和手机 / 电脑在同一局域网

## 安装和使用

1. 从 Releases 下载 `baidu-ps5-v<版本>.elf`，或按下文自己编译。
2. 每次开机后把 payload 发给 ELF 加载器，任选一种方式：
   - 用 Payload 管理器或其它发送工具发送；
   - 命令行：

     ```sh
     /opt/ps5-payload-sdk/bin/prospero-deploy -h <PS5 的 IP> -p 9021 baidu-ps5.elf
     ```
3. 主机会弹出「baidu-ps5 v<版本> 已启动」通知，里面有网页地址（默认端口 18888，例如 `http://<PS5 的 IP>:18888`）。
4. 用手机或电脑浏览器打开这个地址，用百度网盘 App 扫码登录。

再发送一次 payload 会让正在运行的那份退出、由新的接管，升级版本或者修复卡住时直接重发即可。

**建议在网页「设置」里开启 Web 访问认证**：不开的话，局域网内任何人都能打开网页。

## 待机

按电源键后，有任务在进行时程序会请求主机保持运行（在浅待机状态下继续工作），任务做完 30 秒后主机照常睡下。是否继续，按文件所在的盘区分：

| 存储 | 待机时 |
|---|---|
| 内置存储（`/data`） | 继续 |
| M.2 扩展存储（`/mnt/ext1`） | 继续（实际通过待机时不会被卸载的原始挂载 `/mnt/original_m2` 读写） |
| USB 存储（`/mnt/usbN`） | 待机前停下并关闭文件；唤醒、盘恢复后，下载 / 上传自动继续，解压从头重来，其它文件操作提示重新操作 |

- 需要在 PS5「设置 → 省电 → 待机模式中可用的功能」里打开「保持网络连接」。
- 在网页「设置 → 系统管理 → 待机休眠模式」里可以选：永不休眠 / 自动（默认，有任务时保持） / 关闭。
- 待机期间网页打不开，任务在后台照常进行，唤醒后再看结果。

## 数据位置

所有数据都在 PS5 的 `/data/baidu-ps5/` 下：

| 路径 | 内容 |
|---|---|
| `config/app.toml` | 配置 |
| `downloads/` | 默认下载目录（可在网页设置里改，比如改到 M.2 扩展存储，或 `/data/homebrew` 配合 ShadowMount+） |
| `logs/` | 日志 |

## 编译

需要 Linux、[PS5 Payload SDK](https://github.com/ps5-payload-dev/sdk)（默认 `/opt/ps5-payload-sdk`，或设置 `PS5_PAYLOAD_SDK`）、Node.js，以及：

```sh
rustup toolchain install nightly-2026-10-18 --component rust-src
```

```sh
git submodule update --init
ps5/build.sh
```

产出 `ps5/out/baidu-ps5.elf`（网页已打包在内），另有一份同样内容的 `baidu-ps5-v<版本>.elf`，供 Payload 管理器按文件名显示版本。版本号写在 `frontend/package.json`。

测试：

```sh
cd backend && cargo +nightly-2026-10-18 test --features archive
cd frontend && npx vitest run
```

和上游的具体差异、实现细节见 [ps5/README.md](ps5/README.md)，开发过程中的踩坑和实测数据见 [ps5/开发心得.md](ps5/开发心得.md)。

## 已知限制

- payload 不常驻，每次开机都要重新发送。
- 安装 pkg 时的自定义名称只影响安装通知；下载队列和主屏幕显示的是包里自带的游戏名和图标。
- USB 存储待机会断电，USB 上的任务只能在唤醒后继续或重做。
- 深度睡眠唤醒或 Wi-Fi 重连后，程序会自动重新监听端口并再弹一次已启动通知。

## 致谢和许可

- [BaiduPCS-Rust](https://github.com/komorebiCarry/BaiduPCS-Rust)：本项目的基础，网盘功能都来自它
- [ps5-rust](https://github.com/neokuze/ps5-rust)：PS5 编译目标和 Rust 标准库适配（`ps5/ps5-rust` 子模块）
- [PS5 Payload SDK](https://github.com/ps5-payload-dev/sdk)：编译工具链
- UnRAR：rar 解压，使用其自带的许可（见 `backend/vendor/README.md`）

本项目和上游一样采用 [Apache License 2.0](LICENSE)；第三方组件按各自的许可。
