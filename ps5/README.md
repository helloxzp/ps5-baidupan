# baidu-ps5：在越狱 PS5 上运行 BaiduPCS-Rust

把 [BaiduPCS-Rust](https://github.com/komorebiCarry/BaiduPCS-Rust) 的后端编译成 PS5 payload，
在局域网内用手机或电脑浏览器打开网页管理。PS5 编译目标和标准库适配来自
[ps5-rust](https://github.com/neokuze/ps5-rust)（`ps5/ps5-rust` 子模块）。

> 状态：能编译出 payload，**尚未在真机上验证**。

## 编译

需要：Linux、PS5 Payload SDK（`/opt/ps5-payload-sdk`，或设置 `PS5_PAYLOAD_SDK`）、
`rustup toolchain install nightly-2026-10-18 --component rust-src`、Node.js。

```sh
git submodule update --init
ps5/build.sh
```

产出：`ps5/out/baidu-ps5.elf`，网页前端已经打包在里面，只有这一个文件。

## 安装和运行

1. 每次开机：把 payload 发给 ELF 加载器（9021 端口）：

   ```sh
   /opt/ps5-payload-sdk/bin/prospero-deploy -h <PS5 IP> -p 9021 ps5/out/baidu-ps5.elf
   ```

   主机上会弹出 "baidu-ps5 started" 通知，里面就是网页地址（自动识别的局域网 IP）。
2. 在同一局域网的手机或电脑浏览器打开这个地址，扫码登录即可。

所有数据都在 `/data/baidu-ps5/` 下：配置 `config/app.toml`、默认下载目录 `downloads/`、
日志等（网页文件不落盘，直接从 payload 内存提供）。下载目录可以在网页的设置里改，比如改成 `/data/homebrew` 让 ShadowMount+ 自动安装镜像。

## 与上游的差异

- `backend/src/ps5.rs`：启动时切换工作目录到 `/data/baidu-ps5`，通知显示网页地址和崩溃信息；
  前端编译时打包进 payload，从内存提供；补上 SDK 缺少的两个 libunwind 符号。
- `memory-stats` 特性（默认开启）：PS5 版去掉 sysinfo（依赖 PS5 没有的 libkvm），内存监控始终为 0。
- 下载提速（参考 BDpan 的下载引擎）：下载一律走 HTTP/1.1，每个线程一条独立 TCP 连接；
  链接时 `--wrap=connect`，每个 socket 在连接前把接收缓冲从默认 64 KB 提到上限 512 KB（申请 4 MiB，内核压到 512 KB）。
- 一键解压（`archive` 特性，PS5 版开启，`backend/src/archive.rs`）：本地文件页的 zip / 7z / rar 文件旁有「解压」按钮，
  支持密码、7z 分卷（`.7z.001`）和 rar 分卷（从 part1 开始）；解压到同名新文件夹，不覆盖已有文件，
  压缩包里指向目标文件夹以外的路径会被拒绝。rar 用 vendored 的 UnRAR（见 `backend/vendor/README.md`）。
- 安装 pkg（`backend/src/server/handlers/pkg.rs`）：本地文件页 .pkg 旁有「安装」按钮。payload 在
  `http://127.0.0.1:<端口>/pkg-serve/<随机令牌>.pkg` 上提供文件，交给系统 `sceAppInstUtilInstallByPackage`，
  由主机在后台安装（进度看主机通知），安装完成前不要退出 payload。
- 本地文件页可上传（按钮或拖拽，流式写盘、不覆盖同名文件）、下载到浏览器（支持断点续传）、
  预览图片和文本（文本只读前 1 MB，自动识别 UTF-8 / GBK）、重命名、删除。
- 内存：PS5 版用 LTO + `opt-level=s` 编译（ELF 加载器会把整个程序留在内存里），网页 gzip 后打包，
  tokio 工作线程固定 4 个；Sony 的 malloc 不会归还释放的内存，所以 256 KB 以上的块直接 mmap/munmap。
  空闲约 32 MiB，下载后约 35 MiB；每次传输结束日志里记一行「堆内存（传输结束）」。

## 已知限制

- 主机进入待机会冻结 payload，进行中的下载会中断。唤醒后（Wi-Fi 重连后也会）旧的监听 socket 失效
  （accept 报 os error 163）。payload 默认每 5 秒请求一次自己的 `/health`，连续两次无响应就重新绑定端口，
  并再弹一次 ready 通知。间隔在网页「设置 → 系统管理 → 端口自检间隔」里改，0 为关闭。
  有下载或上传任务时 payload 每 30 秒重置一次系统的待机计时（`sceSystemServicePowerTick`，同 BDpan），
  阻止自动待机；没有传输时照常待机。手动按电源键进入待机仍会中断下载。
- payload 不常驻：每次开机都要重新发送。
- 同一时间只运行一份：再发一次 payload 会让正在运行的那份优雅退出（SIGTERM，不响应再 SIGKILL）后接管，
  升级新版本或修复卡住的实例直接重发即可（`/data/baidu-ps5/baidu-ps5.lock` 记录当前进程）。
- 网页没有密码时，局域网内任何人都能访问：建议在设置里开启 Web 访问认证。
