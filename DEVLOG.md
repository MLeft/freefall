# freefall 本地开发日志（DEVLOG）

个人开发分支 `local` 的开发记录，用于 Agent 会话上下文被压缩或丢失后快速恢复现场。

约定：

- 新记录追加在文件顶部（最新在前），不覆盖历史。
- 条目标题用 `## YYYY-MM-DD (序号) — 一句话标题`，同一天按 `(1)` `(2)` 递增、新条目在最上；格式与维护规则见 `.qoder/rules/devlog.md`（可用 `/devlog` 或 `devlog.mjs` 写入与校验）。
- 上游同步必须写明合并区间（`<old>..<new>`）与提交数。
- 只记录事实与结论，不搬运大段代码；文件用仓库相对路径。
- 每条至少覆盖：做了什么、上游新增了什么、冲突如何解决、经验教训、待办。
- **本文件对外可见**（随 `local` 推个人 fork），写法遵守 `.qoder/rules/privacy-redaction.md`：不写绝对路径、具体应用名与可执行文件路径、进程标识/PID、硬件型号、精确 OS 构建号与账号信息；但错误码、状态位、时序与耗时照旧保留。

---

## 2026-12-24 (1) — 合并上游 v0.3.1：Hinglish 安全风险词与 0.3.1 版本发布

### 调整
- 执行源端同步门禁：`fetch` → 快进 `main` 镜像 `29eb69b..88520b2` 并同名推送 `origin/main` → 在 `local` 合并 `upstream/main`，无冲突（合并提交 `d2749de`）。
- 上游新增（2 个提交）：
  - `9c4912d` Safety：把拉丁字母拼写的印地语（Hinglish）风险词纳入安全门禁——发送 `bhej do`/`bhejein`、删除 `mita do`/`hata dein`、购买 `kharidein`/`kharid lo`、支付 `bhugtan karein`、下单 `order karo`、提交 `jama karo`；只匹配精确词形，否定语境（`mat bhejo`/`nahi bhejna`）不触发，英文与天城文检查保持不变；新增 `tests/test_risk_words_hinglish.py`，并同步 Rust 侧 `gate`/`lines` 对拍 fixtures。
  - `88520b2` Release 0.3.1：版本号 0.3.0→0.3.1（`pyproject.toml`、`src/freefall/__init__.py`、`clients/Cargo.toml`/`Cargo.lock`、macOS app `Info.plist`/`Protocol.swift`、Windows MSI 脚本）+ 新增 `docs/release-notes/v0.3.1.md`。

### 涉及文件
- `src/freefall/decide/local.py`、`src/freefall/safety/gate.py`、`tests/test_risk_words_hinglish.py`（新增）、`tests/test_risk_word_forms.py`、`tests/test_gate_bypasses.py`、`clients/brain/gate/tests/fixtures/gate_cases.json`、`clients/brain/lines/tests/fixtures/lines_cases.json`、`docs/release-notes/v0.3.1.md`（新增）、`pyproject.toml`、`src/freefall/__init__.py`、`clients/Cargo.toml`、`clients/Cargo.lock`、`clients/windows/packaging/build-msi.ps1`、`clients/windows/packaging/check-msi.ps1`、`app/Resources/Freefall-Info.plist`、`app/Sources/FreefallCore/Protocol.swift`

### 验证
- 同步门禁：`origin/main..upstream/main=0`、`HEAD..upstream/main=0`、`merge-base --is-ancestor upstream/main HEAD` 成功。
- brain：刷新 editable 安装后 `freefall 0.3.1`；定向用例 522 passed（`test_risk_words_hinglish.py`、`test_risk_word_forms.py`、`test_gate_bypasses.py`、`test_gate_parity_fixture.py`）；全量 `PYTHONUTF8=1 pytest` 7304 passed / 120 skipped / 2 failed（12m10s）。两项失败均为本机 Windows 环境既有问题、与本次合并无关：`tests/test_acting_lock.py::test_another_process_holds_it_until_it_dies`（msvcrt 锁释放余迟，已知）；`tests/test_windows_msi_installer.py::test_the_launcher_stops_when_the_client_fails_and_never_says_ready`（仅 `PYTHONUTF8=1` 下 cmd 输出按 UTF-8 解码报错，去掉该变量单项通过；上游未改该测试）。
- client：`rustup run 1.98.1 cargo build --locked --release -p freefall-windows` 成功（29 s，产物 0.3.1）；`cargo test -p freefall-windows`（`FREEFALL_PYTHON` 指向仓库 `.venv`）exit 0；`cargo test -p freefall-gate -p freefall-lines -p freefall-pycompat` exit 0（含更新后的 gate/lines 对拍 fixtures）。
- 提升与运行：`promote-install.ps1 -NoStart` 输出 v0.3.1、运行副本 `.qoder/run/freefall/bin/freefall-windows.exe` 与构建产物哈希一致；经控制台 `/api/brain/restart` 重启 Brain → `listening=true`、连接测试 exit 0，brain 日志无 error。

### 踩坑记录
- **`PYTHONUTF8=1` 与 Windows 编码类测试此消彼长**：不设置时 `tests/test_ptt_overlay_fits.py::test_overlay_limit_matches_the_app` 因默认 GBK 读 UTF-8 源码失败；设置后该用例通过，但 `tests/test_windows_msi_installer.py::test_the_launcher_stops_when_the_client_fails_and_never_says_ready` 因 cmd 输出按 UTF-8 解码失败（不设置时通过）。两例与本仓库逻辑无关。

### 待办
- 无。

---

## 2026-12-23 (1) — 初始化 fork 二开环境

### 调整
- 远端：`origin` = MLeft/freefall（个人 fork），`upstream` = walidboulanouar/freefall（原作）。
- 分支：`main` 只镜像 `upstream/main`（只快进，跟踪 `upstream/main`，与 `upstream/main` 同为 `29eb69b`）；`local` = 唯一开发分支，已 `git push -u origin local`（起点 `29eb69b`，无本地改动）。
- 本地约定：`.qoder/rules/branch-strategy.md`、`.qoder/rules/privacy-redaction.md`、`.qoder/rules/devlog.md`、`.qoder/scripts/promote-install.ps1`、`.qoder/skills/freefall-local-build-install/SKILL.md`；`.qoder/` 已写入 `.git/info/exclude`。
- 构建与安装（Windows 开发机，Git Bash，本机无 `make`）：
  - brain：`.venv`（`uv venv --python 3.12` + `uv pip install -e ".[dev]"`，editable，直接跑 `src/freefall`，改源码只需重启 brain）；
  - Windows client：`rustup run 1.98.1 cargo build --locked --release --manifest-path clients/Cargo.toml -p freefall-windows --bin freefall-windows` → `clients/target/release/freefall-windows.exe`（固定工具链 1.98.1，经 rsproxy 镜像安装）；
  - 开发运行副本：`.qoder/run/freefall/`（`bin/freefall-windows.exe` 由提升脚本镜像 + `logs/`）；本机另有系统级安装副本（只读，提升脚本永不触碰）；
  - 提升：`pwsh -NoProfile -File .qoder/scripts/promote-install.ps1 [-NoStart] [-Port 8766]`：只停自有进程（`clients/target` 或运行副本下的 client、非安装副本路径且命令行匹配 `-m freefall.cli serve --port <Port>` 的 python）→ 复制 client 并校验哈希 → 起 dev brain → `--fake` 冒烟；端口被非开发进程占用时明确报错；
  - 本地 Web 控制台（loopback 8768）路径改为可配置（`FREEFALL_DEV_ROOT` / `FREEFALL_HOME` / `FREEFALL_PY` / `FREEFALL_CLIENT_EXE`），默认指向开发副本：brain 由控制台从仓库 `.venv` 拉起（loopback 8766），连接自检用运行副本里的 client。
- 上游新增：无（本次未合并上游，`local` 与 `upstream/main` 同为 `29eb69b`）。
- 待办：无。后续上游同步与构建按 `.qoder/skills/freefall-local-build-install/SKILL.md` 流程执行。

### 涉及文件
- `DEVLOG.md`（新增）、`.qoder/rules/branch-strategy.md`、`.qoder/rules/privacy-redaction.md`、`.qoder/rules/devlog.md`、`.qoder/scripts/promote-install.ps1`、`.qoder/skills/freefall-local-build-install/SKILL.md`（`.qoder/` 下文件均为本地约定，不入库）

### 踩坑记录
- **`git fetch upstream main:main` 在 `main` 被检出时被拒**：先切到 `local` 再快进镜像（`refusing to fetch into branch ... checked out`）。
- **Windows venv 的 `.venv\Scripts\python.exe` 是启动器**：会再拉起 base Python 子进程，按进程判断归属要看命令行（`-m freefall.cli serve --port <port>`）而不能只看进程路径。
- **本机 8765 / 8767 已被其它程序占用**：开发 brain 用 loopback 8766。
- **rustup 默认源下载极慢**：用 `RUSTUP_DIST_SERVER=https://rsproxy.cn` 安装固定工具链。
- **系统级安装副本对当前用户不可写**：提升目标放在仓库内 `.qoder/run/freefall`。

### 验证
- brain：pytest `7032 passed / 120 skipped / 2 failed`（约 14.6 分钟，离线）。两个失败均为本机 Windows 环境问题、与本次改动无关且复现稳定：`tests/test_ptt_overlay_fits.py::test_overlay_limit_matches_the_app`（中文 Windows 默认 GBK 读 UTF-8 源码抛 `UnicodeDecodeError`，`PYTHONUTF8=1` 下通过）；`tests/test_acting_lock.py::test_another_process_holds_it_until_it_dies`（Windows 杀进程后 `msvcrt.locking` 字节锁释放有毫秒级余迟，手工复现等 ~0.5s 后即可获取）。
- client：`cargo test --locked -p freefall-windows`（`FREEFALL_PYTHON` 指向仓库 `.venv`）`7 passed / 0 failed`。
- 提升冒烟：运行副本 client `--fake --brain ws://127.0.0.1:8766/v1/session` 退出码 0；控制台 `/api/brain/restart` 返回 `listening=true`、`/api/test` 退出码 0；brain 日志显示 `venv .../.venv` 与 `brain listening on ws://127.0.0.1:8766/v1/session`。

---

<!-- 新条目写在这一行上方，最新在前 -->
