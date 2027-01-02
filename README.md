# note

一个极简网页记事本，加一个 Windows 全局打字特效程序。

## 📝 网页记事本

- https://note.hehu.fun（GitHub Pages）
- https://note.dupal.cn/（腾讯云 COS，内容相同）
- 源码：https://github.com/hehufun/note

- 路径即笔记：`#/foo/bar` 对应一条笔记，复制完整链接即可直达
- 纯前端，内容存 `localStorage`，支持跨设备云端同步
- 界面全 emoji、语言中立，深浅色跟随系统
- VSCode 式行号编辑器；编辑器边缘热区可开关打字特效（默认关闭）

## 🔥 打字特效（firetype）

纯 Rust 单文件 exe，约 560 KB，免管理员、免注入，在任意程序里打字都有反馈。

下载：

- 固定直链：https://note.hehu.fun/firetype.exe
- 腾讯云镜像：https://note.dupal.cn/firetype.exe
- GitHub Release：https://github.com/hehufun/note/releases/latest/download/firetype.exe

- 三种模式：光环 / 打地鼠 / 对线
- 鼠标点击特效、多档声效、连击里程碑、键速标徽
- 右键托盘调整全部参数，悬停菜单项即可预览效果
- 可勾选「开机自启」

## 构建

- 网页：根目录静态文件，直接部署（GitHub Pages / 腾讯云 COS）
- 程序：本地 `python scripts/publish.py --downloads`，或在 GitHub Actions 手动触发 `Build firetype.exe`
