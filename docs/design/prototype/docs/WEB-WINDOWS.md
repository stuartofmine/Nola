# Web 与 Windows 桌面原型

[打开页面原型](../web-windows.html)。截图导航提供六个资源页面、设置、专家管理、会话详情以及 Windows 启动与恢复状态。截图使用中文浅色主题和空数据库。

| 从哪里进入 | 产品行为 |
| --- | --- |
| 左侧「对话」「资源与能力」 | 切换左侧列表，保留当前内容 |
| 「资源与能力」内的今日、活动、自动化、数据中心、模型、能力库 | 在对话旁打开内容标签，支持切换和关闭 |
| 左侧底部「设置」 | 在当前工作区打开设置标签 |
| 顶部「管理专家」 | 在工作区上方打开对话框 |
| 顶部「会话详情」 | 展开右侧面板 |
| Windows 启动与恢复 | Tauri 先显示启动页，连接本地 Host 后载入 Web 工作区。恢复画面采用产品模板和演示故障原因。 |

## 运行真实工作区

在仓库根目录运行以下命令。预览启动独立的本地 Host，使用临时工作区、配置目录和数据库。按 Ctrl+C 退出并清理临时数据。

```sh
npm --prefix apps/web/frontend ci
npm --prefix apps/web/frontend run build
cargo build --locked -p nola-app --bin nola
python3 docs/design/prototype/web-windows-preview.py
```

## 重新生成截图

准备上述构建产物并安装 Chrome，然后运行以下命令。采集脚本点击共享工作区的真实控件，并记录导航控件在画面中的位置。Windows 启动模板由浏览器渲染，原生安装包另行在 Windows 上验收。

```sh
npm --prefix apps/windows ci
npm --prefix apps/windows run pretest:unit
node docs/design/prototype/capture-web-windows.mjs
```
